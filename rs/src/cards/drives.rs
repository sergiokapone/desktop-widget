// Диски: вільне місце, смужка заповнення, світлодіод активності (частота мигання ~ швидкість), безпечне вилучення;
// при наведенні - дуги з відсотком заповнення й стан внутрішніх дисків (температура, знос, швидкість)
use crate::card::*;
use crate::gfx::*;
use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::DeviceIoControl;

const IOCTL_STORAGE_GET_DEVICE_NUMBER: u32 = 0x002D_1080;
const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
const IOCTL_DISK_PERFORMANCE: u32 = 0x0007_0020;

#[derive(Clone)]
struct Drive {
    root: String,   // "C:\"
    letter: String, // "C:"
    label: String,
    free: f64,
    total: f64,
    removable: bool, // знімний або USB/SD за типом шини
    devnum: Option<u32>,
}

impl Drive {
    /// Частка зайнятого, 0..1
    fn used(&self) -> f64 {
        if self.total > 0.0 { (1.0 - self.free / self.total).clamp(0.0, 1.0) } else { 0.0 }
    }
}

/// Журнал стану NVMe (SMART / Health Information)
#[derive(Clone, Debug, PartialEq)]
struct Health {
    alarm: bool,  // сам SSD повідомляє: резерв вичерпано, надійність знижена або лише читання
    temp: i32,    // °C
    wear: u8,     // використаний ресурс, % (буває й понад 100)
    written: f64, // байтів за весь час
    hours: u64,   // у роботі
}

/// Внутрішній фізичний диск для панелі при наведенні
struct Phys {
    name: String, // модель
    ssd: bool,
    temp: Option<i32>,
    health: Option<Health>,
    at: Instant, // коли прочитано
}

/// Опитування дисків у фоновому потоці; коли потік завершився, канал закривається
struct Scan {
    rx: Receiver<Drive>,
    got: Vec<Drive>,
}

#[allow(dead_code)]
pub struct Drives {
    list: Vec<Drive>,
    scan: Option<Scan>,
    scanned: bool, // перше опитування вже було
    sig: String,
    rates: HashMap<u32, (f64, f64)>,            // фізичний диск -> читання, запис, байт/с
    prev: HashMap<u32, ((i64, i64), Instant)>, // лічильники байтів
    phys: HashMap<u32, Phys>,
    shown: Cell<bool>, // панель подробиць намальовано після останнього tick
    clock: Instant,
    mode: &'static str,
    max_hz: f64,
    drawn: Vec<bool>,
    ejecting: Option<String>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn open_vol(letter: &str) -> Option<HANDLE> {
    let p = wide(&format!("\\\\.\\{letter}"));
    unsafe { CreateFileW(PCWSTR(p.as_ptr()), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None).ok() }
}

fn ioctl(h: HANDLE, code: u32, inp: Option<&[u8]>, out: &mut [u8]) -> bool {
    let mut ret = 0u32;
    unsafe { DeviceIoControl(h, code, inp.map(|b| b.as_ptr() as *const c_void), inp.map_or(0, |b| b.len() as u32), Some(out.as_mut_ptr() as *mut c_void), out.len() as u32, Some(&mut ret), None).is_ok() }
}

fn device_number(h: HANDLE) -> Option<u32> {
    let mut b = [0u8; 12];
    if ioctl(h, IOCTL_STORAGE_GET_DEVICE_NUMBER, None, &mut b) {
        Some(u32::from_le_bytes(b[4..8].try_into().unwrap()))
    } else {
        None
    }
}

/// Властивість накопичувача (STORAGE_PROPERTY_ID) звичайним запитом; прав адміністратора не треба
fn property(h: HANDLE, id: u32, len: usize) -> Option<Vec<u8>> {
    let mut q = [0u8; 12];
    q[..4].copy_from_slice(&id.to_le_bytes());
    let mut out = vec![0u8; len];
    ioctl(h, IOCTL_STORAGE_QUERY_PROPERTY, Some(&q), &mut out).then_some(out)
}

fn bus_type(h: HANDLE) -> u32 {
    property(h, 0, 1024).map_or(0, |d| u32::from_le_bytes(d[28..32].try_into().unwrap())) // StorageDeviceProperty
}

/// Прочитано й записано, байтів
fn disk_bytes(h: HANDLE) -> Option<(i64, i64)> {
    let mut b = [0u8; 96];
    if ioctl(h, IOCTL_DISK_PERFORMANCE, None, &mut b) {
        Some((i64::from_le_bytes(b[0..8].try_into().unwrap()), i64::from_le_bytes(b[8..16].try_into().unwrap())))
    } else {
        None
    }
}

/// Виробник і модель з STORAGE_DEVICE_DESCRIPTOR
fn model(desc: &[u8]) -> String {
    let part = |o: usize| {
        let at = u32::from_le_bytes(desc[o..o + 4].try_into().unwrap()) as usize;
        let b = if at > 0 && at < desc.len() { &desc[at..] } else { &[][..] };
        let end = b.iter().position(|c| *c == 0).unwrap_or(b.len());
        String::from_utf8_lossy(&b[..end]).replace('_', " ").trim().to_string()
    };
    format!("{} {}", part(12), part(16)).trim().to_string()
}

/// Розбір журналу 0x02 (NVMe Base Specification, SMART / Health Information)
fn parse_health(b: &[u8]) -> Option<Health> {
    if b.len() < 136 {
        return None;
    }
    let n = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap());
    let kelvin = u16::from_le_bytes([b[1], b[2]]) as i32;
    // один блок лічильника запису - 1000 секторів по 512 байтів
    (kelvin > 0).then(|| Health { alarm: b[0] & 0b1101 != 0, temp: kelvin - 273, wear: b[5], written: n(48) as f64 * 512000.0, hours: n(128) })
}

fn nvme_health(h: HANDLE) -> Option<Health> {
    // STORAGE_PROPERTY_QUERY + STORAGE_PROTOCOL_SPECIFIC_DATA (40 байтів), далі місце під сам журнал (512)
    let mut q = [0u8; 8 + 40 + 512];
    for (o, v) in [(0, 50u32), (8, 3), (12, 2), (16, 2), (24, 40), (28, 512)] {
        // StorageDeviceProtocolSpecificProperty; NVMe, сторінка журналу 0x02, зсув і довжина даних
        q[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
    let mut out = vec![0u8; q.len()];
    if ioctl(h, IOCTL_STORAGE_QUERY_PROPERTY, Some(&q), &mut out) { parse_health(&out[48..]) } else { None }
}

/// Температура диска, який не NVMe: перший датчик, якщо драйвер його показує
fn temperature(h: HANDLE) -> Option<i32> {
    let d = property(h, 52, 512)?; // StorageDeviceTemperatureProperty
    let t = i16::from_le_bytes([d[26], d[27]]) as i32;
    (u16::from_le_bytes([d[12], d[13]]) > 0 && (1..=120).contains(&t)).then_some(t)
}

fn describe(h: HANDLE) -> Phys {
    let health = nvme_health(h);
    let temp = health.as_ref().map(|x| x.temp).or_else(|| temperature(h));
    let ssd = property(h, 7, 12).map_or(false, |p| p[8] == 0); // StorageDeviceSeekPenaltyProperty: немає часу пошуку - не обертається
    Phys { name: property(h, 0, 1024).map(|d| model(&d)).unwrap_or_default(), ssd, temp, health, at: Instant::now() }
}

/// "48 з 150 ГБ": зайнято з усього, як у Провіднику (1 ГБ = 1024³ байтів)
fn used_of(used: f64, total: f64) -> String {
    const GB: f64 = 1073741824.0;
    let (unit, div, dec) = if total >= 1000.0 * GB { ("ТБ", 1024.0 * GB, 1) } else if total >= GB { ("ГБ", GB, 0) } else { ("МБ", GB / 1024.0, 0) };
    format!("{} з {} {unit}", num(used / div, dec, true), num(total / div, dec, true))
}

/// Безпечне вилучення: знаходимо вузол пристрою диска з тим самим номером і просимо ОС вилучити найближчого знімного предка
fn eject(letter: &str) -> String {
    let Some(h) = open_vol(letter) else { return "не вдалося відкрити диск".into() };
    let num = device_number(h);
    unsafe {
        let _ = CloseHandle(h);
    }
    let Some(num) = num else { return "не знайдено фізичний диск".into() };
    unsafe {
        let guid = windows::core::GUID::from_u128(0x53f56307_b6bf_11d0_94f2_00a0c91efb8b);
        let Ok(set) = SetupDiGetClassDevsW(Some(&guid), None, None, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE) else { return "SetupDi".into() };
        let mut found: Option<u32> = None;
        let mut i = 0;
        loop {
            let mut ifd = SP_DEVICE_INTERFACE_DATA { cbSize: std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32, ..Default::default() };
            if SetupDiEnumDeviceInterfaces(set, None, &guid, i, &mut ifd).is_err() {
                break;
            }
            i += 1;
            let mut need = 0u32;
            let _ = SetupDiGetDeviceInterfaceDetailW(set, &ifd, None, 0, Some(&mut need), None);
            if need == 0 {
                continue;
            }
            let mut buf = vec![0u8; need as usize + 8];
            let det = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            (*det).cbSize = if cfg!(target_pointer_width = "64") { 8 } else { 6 };
            let mut dev = SP_DEVINFO_DATA { cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
            if SetupDiGetDeviceInterfaceDetailW(set, &ifd, Some(det), need, None, Some(&mut dev)).is_err() {
                continue;
            }
            let path = PCWSTR((*det).DevicePath.as_ptr());
            if let Ok(dh) = CreateFileW(path, 0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None) {
                let n = device_number(dh);
                let _ = CloseHandle(dh);
                if n == Some(num) {
                    found = Some(dev.DevInst);
                    break;
                }
            }
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
        let Some(mut dev) = found else { return "пристрій не знайдено".into() };
        for _ in 0..8 {
            let mut caps = 0u32;
            let mut len = 4u32;
            let r = CM_Get_DevNode_Registry_PropertyW(dev, CM_DRP_CAPABILITIES, None, Some(&mut caps as *mut u32 as *mut c_void), &mut len, 0);
            if r == CR_SUCCESS && caps & 0x4 != 0 {
                let mut veto = PNP_VETO_TYPE(0);
                let mut name = [0u16; 260];
                let r = CM_Request_Device_EjectW(dev, Some(&mut veto), Some(&mut name), 0);
                if r == CR_SUCCESS {
                    return String::new();
                }
                let n = String::from_utf16_lossy(&name).trim_end_matches('\0').to_string();
                return if n.is_empty() { format!("відмова, код {}", r.0) } else { format!("зайнятий: {n}") };
            }
            let mut par = 0u32;
            if CM_Get_Parent(&mut par, dev, 0) != CR_SUCCESS {
                break;
            }
            dev = par;
        }
    }
    "для цього диска немає безпечного вилучення".into()
}

/// Усі томи з носієм. У фоновому потоці, бо порожній кардридер відповідає сотні мілісекунд, і віджет на цей час завмирав би;
/// внутрішні диски - першими, щоб вони не чекали на змінні
fn scan(only_removable: bool, tx: &Sender<Drive>) {
    let mask = unsafe { GetLogicalDrives() };
    for want in [3, 2] {
        for i in (0..26u32).filter(|i| mask & (1 << i) != 0) {
            let letter = format!("{}:", (b'A' + i as u8) as char);
            let root = format!("{letter}\\");
            let rw = wide(&root);
            if unsafe { GetDriveTypeW(PCWSTR(rw.as_ptr())) } != want {
                continue;
            }
            let Some(d) = volume(root, letter, &rw, want == 2) else { continue };
            if (d.removable || !only_removable) && tx.send(d).is_err() {
                return; // уже почалося нове опитування
            }
        }
    }
}

/// Один том; None - немає носія або том не читається
fn volume(root: String, letter: String, rw: &[u16], removable: bool) -> Option<Drive> {
    let (mut avail, mut total, mut fr) = (0u64, 0u64, 0u64);
    let mut lab = [0u16; 261];
    unsafe {
        GetDiskFreeSpaceExW(PCWSTR(rw.as_ptr()), Some(&mut avail), Some(&mut total), Some(&mut fr)).ok()?;
        GetVolumeInformationW(PCWSTR(rw.as_ptr()), Some(&mut lab), None, None, None, None).ok()?;
    }
    let label = String::from_utf16_lossy(&lab).trim_end_matches('\0').to_string();
    let (mut devnum, mut ext) = (None, false);
    if let Some(h) = open_vol(&letter) {
        devnum = device_number(h);
        ext = matches!(bus_type(h), 7 | 12 | 13);
        unsafe {
            let _ = CloseHandle(h);
        }
    }
    Some(Drive { root, letter, label, free: avail as f64, total: total as f64, removable: removable || ext, devnum })
}

impl Drives {
    pub fn new() -> Drives {
        Drives { list: vec![], scan: None, scanned: false, sig: String::new(), rates: HashMap::new(), prev: HashMap::new(), phys: HashMap::new(), shown: Cell::new(false), clock: Instant::now(), mode: "all", max_hz: 3.0, drawn: vec![], ejecting: None }
    }

    fn led_mode(env: &Env) -> &'static str {
        match env.cfg.get("diskLeds") {
            Some(serde_json::Value::Bool(true)) => "all",
            Some(serde_json::Value::Bool(false)) => "off",
            Some(v) => match v.as_str().unwrap_or("").to_lowercase().as_str() {
                "removable" => "removable",
                "off" | "false" => "off",
                _ => "all",
            },
            None => "all",
        }
    }

    /// Запустити нове опитування (незавершене старе відкидається). Лише найперше трохи чекаємо, щоб у першому кадрі вже були диски
    fn refresh(&mut self, env: &Env) {
        let only_removable = env.cfg.s("drivesShow", "all").to_lowercase() == "removable";
        let (tx, rx) = channel();
        std::thread::spawn(move || scan(only_removable, &tx));
        self.scan = Some(Scan { rx, got: vec![] });
        if !self.scanned {
            self.scanned = true;
            self.collect(Duration::from_millis(50));
            if let Some(s) = &self.scan {
                let part = s.got.clone(); // повільний пристрій ще не відповів: показуємо решту
                self.set_list(part);
            }
        }
    }

    /// Забрати знайдене фоновим опитуванням, чекаючи не довше wait; список міняється, лише коли воно завершилося
    fn collect(&mut self, wait: Duration) {
        let until = Instant::now() + wait;
        while let Some(s) = &mut self.scan {
            match s.rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(d) => s.got.push(d),
                Err(RecvTimeoutError::Timeout) => return,
                Err(RecvTimeoutError::Disconnected) => {
                    let all = std::mem::take(&mut s.got);
                    self.scan = None;
                    self.set_list(all);
                }
            }
        }
    }

    fn set_list(&mut self, mut list: Vec<Drive>) {
        list.sort_by(|a, b| a.letter.cmp(&b.letter));
        self.phys.retain(|n, _| list.iter().any(|d| d.devnum == Some(*n)));
        self.list = list;
    }

    /// Стан внутрішніх дисків: один раз для кожного нового, а далі - лише поки видно панель подробиць (раз на 5 с)
    fn read_phys(&mut self, shown: bool) {
        for d in self.list.iter().filter(|d| !d.removable) {
            let Some(n) = d.devnum else { continue };
            if self.phys.get(&n).map_or(false, |p| !shown || p.at.elapsed().as_secs() < 5) {
                continue;
            }
            if let Some(h) = open_vol(&d.letter) {
                self.phys.insert(n, describe(h));
                unsafe {
                    let _ = CloseHandle(h);
                }
            }
        }
    }

    fn sample_rates(&mut self) {
        let mut sums: HashMap<u32, (f64, f64)> = HashMap::new();
        let now = Instant::now();
        for d in &self.list {
            let Some(n) = d.devnum else { continue };
            if let Some(h) = open_vol(&d.letter) {
                let b = disk_bytes(h);
                unsafe {
                    let _ = CloseHandle(h);
                }
                if let Some(b) = b {
                    let key = n * 100 + (d.letter.as_bytes()[0] - b'A') as u32 % 100 + 1000000; // лічильник по тому, потім сума по диску
                    let sum = sums.entry(n).or_insert((0.0, 0.0));
                    // давній вимір (комп'ютер спав, панель не відкривали) дав би середнє за весь цей час, а не швидкість зараз
                    if let Some((pb, pt)) = self.prev.get(&key).filter(|p| now.duration_since(p.1).as_secs() < 5) {
                        let dt = now.duration_since(*pt).as_secs_f64().max(0.2);
                        sum.0 += (b.0 - pb.0).max(0) as f64 / dt;
                        sum.1 += (b.1 - pb.1).max(0) as f64 / dt;
                    }
                    self.prev.insert(key, (b, now));
                }
            }
        }
        self.rates = sums;
    }

    fn led_on(&self, d: &Drive, mode: &str, max_hz: f64) -> bool {
        let _ = mode;
        let Some(n) = d.devnum else { return false };
        let kb = self.rates.get(&n).map_or(0.0, |r| r.0 + r.1) / 1024.0;
        if kb < 0.5 {
            return false;
        }
        let hz = max_hz.min(0.8 + 0.55 * kb.max(1.0).log10());
        (self.clock.elapsed().as_secs_f64() * hz) % 1.0 < 0.5
    }

    fn show_led(&self, d: &Drive, mode: &str) -> bool {
        mode == "all" || (mode == "removable" && d.removable)
    }

    /// Дуги заповнення, по одній на том: відсоток, літера, зайнято з усього; повертає висоту
    fn rings(&self, cv: &mut Cv, w: f32) -> f32 {
        const ROW: f32 = 83.0;
        let n = self.list.len();
        let cols = ((w / 70.0) as usize).clamp(1, n.max(1));
        let cw = (w / cols as f32).min(100.0);
        if !cv.dry {
            let lab = T::new(10.0).semi().c("#D5DEE7").center();
            let small = T::new(9.0).c("#9FB6CC").center();
            for (k, row) in self.list.chunks(cols).enumerate() {
                let (x0, y) = ((w - cw * row.len() as f32) / 2.0, k as f32 * ROW);
                for (i, d) in row.iter().enumerate() {
                    let x = x0 + i as f32 * cw;
                    let u = d.used();
                    super::gauges::ring(cv, x + (cw - 60.0) / 2.0, y, u as f32 * 100.0, lcol(level(u, 0.85, 0.95)).unwrap_or(OK));
                    cv.text(&lab, &d.letter, x, y + 53.0, cw);
                    cv.text(&small, &used_of(d.total - d.free, d.total), x, y + 66.0, cw);
                }
            }
        }
        n.div_ceil(cols) as f32 * ROW
    }

    /// Внутрішній диск: модель, швидкість, стан; повертає висоту (0 - диск нічого про себе не повідомляє)
    fn state(&self, cv: &mut Cv, y: f32, w: f32, n: u32, p: &Phys) -> f32 {
        let st = state_line(p);
        if st.is_empty() {
            return 0.0;
        }
        if !cv.dry {
            let gray = "#9FB6CC";
            let small = T::new(9.0).c(gray).trim();
            let (rd, wr) = self.rates.get(&n).copied().unwrap_or_default();
            let mb = |b: f64| num(b / 1048576.0, if b < 104857600.0 { 1 } else { 0 }, true);
            let speed = format!("читання {} · запис {} МБ/с", mb(rd), mb(wr));
            let sw = cv.width(&small, &speed);
            cv.rect(0.0, y + 2.0, w, 1.0, 0.0, hex("#22FFFFFF"));
            cv.text(&T::new(9.5).semi().c("#D5DEE7").trim(), &p.name, 0.0, y + 6.0, w - sw - 8.0);
            cv.text(&small.clone().right(), &speed, 0.0, y + 6.5, w);
            let mut x = 0.0;
            for (i, (t, c)) in st.iter().enumerate() {
                if i > 0 {
                    cv.text(&small, " · ", x, y + 19.0, w);
                    x += cv.width(&small, " · ");
                }
                cv.text(&small.clone().c(c.unwrap_or(gray)), t, x, y + 19.0, (w - x).max(1.0));
                x += cv.width(&small, t);
            }
        }
        32.0
    }
}

/// Рядок стану диска: шматки тексту з кольором (None - звичайний)
fn state_line(p: &Phys) -> Vec<(String, Option<&'static str>)> {
    let mut out = vec![];
    if let Some(t) = p.temp {
        let (warn, bad) = if p.ssd { (60.0, 70.0) } else { (50.0, 60.0) };
        out.push((format!("{t} °C"), lcol(level(t as f64, warn, bad))));
    }
    if let Some(h) = &p.health {
        out.push((format!("знос {}%", h.wear), lcol(level(h.wear as f64, 80.0, 95.0))));
        if h.alarm {
            out.push(("SSD попереджає про збій".into(), Some(BAD)));
            return out;
        }
        // ресурс SSD виробники рахують у десяткових терабайтах
        let tb = h.written / 1e12;
        out.push((if tb >= 1.0 { format!("записано {} ТБ", num(tb, 1, true)) } else { format!("записано {} ГБ", num(tb * 1000.0, 0, false)) }, None));
        out.push((format!("{} год роботи", group(h.hours as f64)), None));
    }
    out
}

impl Card for Drives {
    fn key(&self) -> String {
        "drives".into()
    }
    fn warn(&self) -> u8 {
        let m = self.list.iter().map(Drive::used).fold(0.0, f64::max);
        if m >= 0.97 {
            2
        } else if m >= 0.90 {
            1
        } else {
            0
        }
    }
    fn tick(&mut self, env: &mut Env) {
        self.collect(Duration::ZERO);
        if self.scan.is_none() && (env.tick % 5 == 0 || self.list.is_empty()) {
            self.refresh(env);
        }
        self.mode = Drives::led_mode(env);
        self.max_hz = env.cfg.f("ledMaxHz", 3.0);
        let shown = self.shown.take();
        if self.mode != "off" || shown {
            self.sample_rates();
        }
        if env.tick > 1 {
            self.read_phys(shown); // не на першому кадрі: запит стану SSD триває кілька мілісекунд
        }
    }
    fn dirty(&mut self) -> bool {
        let st: Vec<bool> = self.list.iter().map(|d| self.show_led(d, self.mode) && d.devnum.map_or(false, |n| self.rates.contains_key(&n)) && self.led_on(d, self.mode, self.max_hz)).collect();
        st != self.drawn
    }
    fn data(&mut self, sub: &str, res: Result<String, String>, env: &mut Env) {
        if sub == "eject" {
            self.ejecting = None;
            let t = res.unwrap_or_default();
            let (root, err) = t.split_once('|').unwrap_or((&t, ""));
            env.log(&format!("eject {root}: {}", if err.is_empty() { "ok" } else { err }));
            env.toast.push((if err.is_empty() { "Диск можна витягти" } else { "Диск не вилучено" }.into(), format!("{root} {err}")));
            self.refresh(env);
        }
    }
    fn click(&mut self, id: i32, env: &mut Env) {
        if id >= 1000 && self.ejecting.is_none() {
            if let Some(d) = self.list.get((id - 1000) as usize) {
                let (root, letter) = (d.root.clone(), d.letter.clone());
                self.ejecting = Some(root.clone());
                env.spawn("drives|eject", move || Ok(format!("{root}|{}", eject(&letter))));
            }
        }
    }
    fn wide(&self, _env: &Env) -> bool {
        false // диски завжди один під одним
    }
    /// Те, чого немає на самій картці: відсотки й стан внутрішніх дисків
    fn details(&self, cv: &mut Cv, w: f32, _env: &Env) -> f32 {
        self.shown.set(true);
        if self.list.is_empty() {
            return 0.0;
        }
        let mut y = self.rings(cv, w);
        let mut ids: Vec<&u32> = self.phys.keys().collect();
        ids.sort();
        for n in ids {
            y += self.state(cv, y, w, *n, &self.phys[n]);
        }
        y
    }
    fn content(&mut self, cv: &mut Cv, w_all: f32, env: &Env) -> f32 {
        let w = w_all;
        let mode = Drives::led_mode(env);
        let max_hz = env.cfg.f("ledMaxHz", 3.0);
        let name_t = T::new(10.5).semi().trim();
        let free_t = T::new(9.5).c("#9FB2C4").right();
        let ej_t = T::new(13.0).bold().sym().c("#7FB4E8").right();
        if self.list.is_empty() {
            let t = T::new(10.0).c("#9FB2C4").center();
            let h = cv.line_h(&t);
            if !cv.dry {
                cv.text(&t, "Змінних дисків немає", 0.0, 4.0, w);
            }
            return h + 8.0;
        }
        let has_ej = self.list.iter().any(|d| d.removable);
        let nh = cv.line_h(&name_t);
        let fh = cv.line_h(&free_t);
        let eh = cv.line_h(&ej_t) - 2.0;
        let row_h_of = |d: &Drive| nh.max(fh).max(if d.removable { eh } else { 0.0 });
        let _ = has_ej;
        let cell_h = self.list.iter().map(|d| 3.0 + row_h_of(d) + 2.0 + 6.0 + 3.0).fold(0.0, f32::max);
        // горизонтально й широка картка: диски в дві колонки (відступ між ними 10)
        let two = false; // диски завжди один під одним, навіть у горизонтальному режимі
        let rows = if two { (self.list.len() + 1) / 2 } else { self.list.len() };
        let total = cell_h * rows as f32;
        let w = if two { (w_all - 10.0) / 2.0 } else { w_all };
        if cv.dry {
            return total;
        }
        let mut drawn = Vec::new();
        for (i, d) in self.list.iter().enumerate() {
            let (col, row) = if two { (i % 2, i / 2) } else { (0, i) };
            let y = row as f32 * cell_h + 3.0;
            let ox0 = cv.ox;
            cv.ox = ox0 + col as f32 * (w + 10.0);
            let rh = row_h_of(d);
            let used = d.used() as f32;
            let free_txt = format!("{} ГБ", ((d.free / 1073741824.0) + 0.5).floor() as i64);
            let fw = cv.width(&free_t, &free_txt);
            let mut right = w;
            if d.removable {
                let ew = cv.width(&ej_t, "\u{23CF}");
                let hov = cv.hov(1000 + i as i32);
                let t = ej_t.clone().c(if hov { "#FFFFFF" } else { "#7FB4E8" });
                cv.text(&t, "\u{23CF}", right - ew, y - 2.0, ew);
                cv.hit(right - ew - 6.0, y - 2.0, ew + 6.0, eh + 2.0, 1000 + i as i32);
                right -= ew + 6.0;
            }
            cv.text(&free_t, &free_txt, right - fw, y + (rh - fh) / 2.0, fw);
            right -= fw;
            let show_led = self.show_led(d, mode);
            let mut x = 0.0;
            if show_led {
                let has_inst = d.devnum.is_some() && self.rates.contains_key(&d.devnum.unwrap());
                let on = has_inst && self.led_on(d, mode, max_hz);
                drawn.push(on);
                let (f, s) = if on { ("#46FF7F", "#B5FFD0") } else { ("#1C3B27", "#2E6144") };
                let (mut cf, mut cs) = (hex(f), hex(s));
                if !has_inst {
                    cf[3] = (cf[3] as f32 * 0.25) as u8;
                    cs[3] = (cs[3] as f32 * 0.25) as u8;
                }
                cv.circle(4.0, y + nh / 2.0, 3.5, cf);
                cv.circle_line(4.0, y + nh / 2.0, 3.5, cs, 1.0);
                x = 13.0;
            } else {
                drawn.push(false);
            }
            let label = if d.label.is_empty() { "Диск" } else { &d.label };
            cv.text(&name_t, &format!("{} ({})", label, d.letter), x, y, (right - x - 2.0).max(10.0));
            // смужка заповнення
            let by = y + rh + 2.0;
            cv.rect(0.0, by, w, 6.0, 3.0, hex("#33FFFFFF"));
            let (a, b) = ((used as f32).max(0.01), (1.0 - used).max(0.01));
            let fwid = w * a / (a + b);
            let col = lcol(level(used as f64, 0.85, 0.95)).unwrap_or("#3FA7FF");
            cv.rect(0.0, by, fwid, 6.0, 3.0, hex(col));
            cv.ox = ox0;
        }
        self.drawn = drawn;
        total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvme_log() {
        let mut b = [0u8; 512];
        assert_eq!(parse_health(&b), None); // порожній журнал - не стан
        b[1..3].copy_from_slice(&308u16.to_le_bytes());
        b[5] = 7;
        b[48..56].copy_from_slice(&2_000_000u64.to_le_bytes());
        b[128..136].copy_from_slice(&8257u64.to_le_bytes());
        assert_eq!(parse_health(&b), Some(Health { alarm: false, temp: 35, wear: 7, written: 1.024e12, hours: 8257 }));
        b[0] = 0b10; // лише перегрів: його видно з температури
        assert!(!parse_health(&b).unwrap().alarm);
        b[0] = 0b100;
        assert!(parse_health(&b).unwrap().alarm);
        assert_eq!(parse_health(&b[..100]), None);
    }

    #[test]
    fn labels() {
        const GB: f64 = 1073741824.0;
        assert_eq!(used_of(48.3 * GB, 150.0 * GB), "48 з 150 ГБ");
        assert_eq!(used_of(1300.0 * GB, 1862.0 * GB), "1,3 з 1,8 ТБ");
        assert_eq!(used_of(0.25 * GB, 0.5 * GB), "256 з 512 МБ");
    }

    #[test]
    fn slow_reader_does_not_block() {
        let d = |l: &str| Drive { root: format!("{l}\\"), letter: l.into(), label: String::new(), free: 1.0, total: 4.0, removable: false, devnum: None };
        let letters = |c: &Drives| c.list.iter().map(|d| d.letter.clone()).collect::<Vec<_>>();
        let (tx, rx) = channel();
        let mut c = Drives::new();
        c.list = vec![d("C:")];
        c.scan = Some(Scan { rx, got: vec![] });
        tx.send(d("D:")).unwrap();
        let t = Instant::now();
        c.collect(Duration::ZERO); // потік ще чекає на кардридер
        assert!(t.elapsed().as_millis() < 20);
        assert_eq!(letters(&c), ["C:"]); // неповний список картку не міняє
        tx.send(d("C:")).unwrap();
        drop(tx);
        c.collect(Duration::ZERO);
        assert!(c.scan.is_none());
        assert_eq!(letters(&c), ["C:", "D:"]);
        assert_eq!(c.list[0].used(), 0.75);
    }

    #[test]
    fn scan_finds_system_drive() {
        let (tx, rx) = channel();
        scan(false, &tx);
        drop(tx);
        let all: Vec<Drive> = rx.iter().collect();
        assert!(all.iter().any(|d| d.letter == "C:" && d.total > d.free && !d.removable));
    }
}
