// Диски: вільне місце, смужка заповнення, світлодіод активності (частота мигання ~ швидкість), безпечне вилучення
use crate::card::*;
use crate::gfx::*;
use std::collections::HashMap;
use std::ffi::c_void;
use std::time::Instant;
use windows::core::PCWSTR;
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::DeviceIoControl;

const IOCTL_STORAGE_GET_DEVICE_NUMBER: u32 = 0x002D_1080;
const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
const IOCTL_DISK_PERFORMANCE: u32 = 0x0007_0020;

struct Drive {
    root: String,   // "C:\"
    letter: String, // "C:"
    label: String,
    free: f64,
    total: f64,
    removable: bool, // знімний або USB/SD за типом шини
    devnum: Option<u32>,
}

#[allow(dead_code)]
pub struct Drives {
    list: Vec<Drive>,
    ext_cache: HashMap<String, bool>,
    sig: String,
    rates: HashMap<u32, f64>,              // фізичний диск -> байт/с
    prev: HashMap<u32, (i64, Instant)>,    // лічильники байтів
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

fn bus_type(h: HANDLE) -> u32 {
    let q = [0u8; 12]; // StorageDeviceProperty, PropertyStandardQuery
    let mut out = vec![0u8; 1024];
    if ioctl(h, IOCTL_STORAGE_QUERY_PROPERTY, Some(&q), &mut out) {
        u32::from_le_bytes(out[28..32].try_into().unwrap())
    } else {
        0
    }
}

fn disk_bytes(h: HANDLE) -> Option<i64> {
    let mut b = [0u8; 96];
    if ioctl(h, IOCTL_DISK_PERFORMANCE, None, &mut b) {
        Some(i64::from_le_bytes(b[0..8].try_into().unwrap()) + i64::from_le_bytes(b[8..16].try_into().unwrap()))
    } else {
        None
    }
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

impl Drives {
    pub fn new() -> Drives {
        Drives { list: vec![], ext_cache: HashMap::new(), sig: String::new(), rates: HashMap::new(), prev: HashMap::new(), clock: Instant::now(), mode: "all", max_hz: 3.0, drawn: vec![], ejecting: None }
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

    fn refresh(&mut self, env: &Env) {
        let list_mode = env.cfg.s("drivesShow", "all").to_lowercase();
        let mask = unsafe { GetLogicalDrives() };
        let mut out = Vec::new();
        for i in 0..26u32 {
            if mask & (1 << i) == 0 {
                continue;
            }
            let letter = format!("{}:", (b'A' + i as u8) as char);
            let root = format!("{letter}\\");
            let rw = wide(&root);
            let dt = unsafe { GetDriveTypeW(PCWSTR(rw.as_ptr())) };
            if dt != 2 && dt != 3 {
                continue;
            }
            let (mut avail, mut total, mut fr) = (0u64, 0u64, 0u64);
            if unsafe { GetDiskFreeSpaceExW(PCWSTR(rw.as_ptr()), Some(&mut avail), Some(&mut total), Some(&mut fr)) }.is_err() {
                continue;
            }
            let mut lab = [0u16; 261];
            let ok = unsafe { GetVolumeInformationW(PCWSTR(rw.as_ptr()), Some(&mut lab), None, None, None, None) }.is_ok();
            if !ok {
                continue;
            }
            let label = String::from_utf16_lossy(&lab).trim_end_matches('\0').to_string();
            let h = open_vol(&letter);
            let devnum = h.and_then(device_number);
            // якщо том не відкрився, нічого не запам'ятовуємо: спитаємо наступного разу
            let ext = match (self.ext_cache.get(&letter), h) {
                (Some(e), _) => *e,
                (None, Some(h)) => *self.ext_cache.entry(letter.clone()).or_insert(matches!(bus_type(h), 7 | 12 | 13)),
                (None, None) => false,
            };
            if let Some(h) = h {
                unsafe {
                    let _ = CloseHandle(h);
                }
            }
            let removable = dt == 2 || ext;
            if list_mode == "removable" && !removable {
                continue;
            }
            out.push(Drive { root, letter, label, free: avail as f64, total: total as f64, removable, devnum });
        }
        self.ext_cache.retain(|l, _| mask & (1 << (l.as_bytes()[0] - b'A')) != 0); // під тією ж літерою може з'явитися інший диск
        self.list = out;
    }

    fn sample_rates(&mut self) {
        let mut sums: HashMap<u32, f64> = HashMap::new();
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
                    let rate = match self.prev.get(&key) {
                        Some((pb, pt)) => ((b - pb).max(0)) as f64 / now.duration_since(*pt).as_secs_f64().max(0.2),
                        None => 0.0,
                    };
                    self.prev.insert(key, (b, now));
                    *sums.entry(n).or_insert(0.0) += rate;
                }
            }
        }
        self.rates = sums;
    }

    fn led_on(&self, d: &Drive, mode: &str, max_hz: f64) -> bool {
        let _ = mode;
        let Some(n) = d.devnum else { return false };
        let kb = self.rates.get(&n).copied().unwrap_or(0.0) / 1024.0;
        if kb < 0.5 {
            return false;
        }
        let hz = max_hz.min(0.8 + 0.55 * kb.max(1.0).log10());
        (self.clock.elapsed().as_secs_f64() * hz) % 1.0 < 0.5
    }

    fn show_led(&self, d: &Drive, mode: &str) -> bool {
        mode == "all" || (mode == "removable" && d.removable)
    }
}

impl Card for Drives {
    fn key(&self) -> String {
        "drives".into()
    }
    fn warn(&self) -> u8 {
        let m = self.list.iter().map(|d| if d.total > 0.0 { (1.0 - d.free / d.total).clamp(0.0, 1.0) } else { 0.0 }).fold(0.0, f64::max);
        if m >= 0.97 {
            2
        } else if m >= 0.90 {
            1
        } else {
            0
        }
    }
    fn tick(&mut self, env: &mut Env) {
        if env.tick % 5 == 0 || self.list.is_empty() {
            self.refresh(env);
        }
        self.mode = Drives::led_mode(env);
        self.max_hz = env.cfg.f("ledMaxHz", 3.0);
        if self.mode != "off" {
            self.sample_rates();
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
            let used = if d.total > 0.0 { (1.0 - d.free / d.total).clamp(0.0, 1.0) } else { 0.0 } as f32;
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

