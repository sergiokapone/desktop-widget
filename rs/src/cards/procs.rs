// Найважчі процеси: три найбільші за навантаженням ЦП і найбільший за пам'яттю; клік по процесу відкриває його в Argus
// (або диспетчер завдань), а при наведенні - графік ЦП і диска за 10 хв та довші списки
use crate::card::*;
use crate::gfx::*;
use std::collections::{HashMap, VecDeque};
use std::time::Instant;
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Threading::*;

const IOCTL_DISK_PERFORMANCE: u32 = 0x0007_0020;
/// точок на графіку: 10 хв по одному виміру на 10 с
const HIST: usize = 61;
/// рядків у списках панелі: завжди стільки, щоб панель не міняла розмір
const TOP_CPU: usize = 8;
const TOP_MEM: usize = 5;

/// Усі процеси з однією назвою разом
#[derive(Clone, Default)]
struct Agg {
    name: String,
    n: u32,
    cpu: f64, // % усього процесора
    mem: f64, // байтів
    io: f64,  // байтів/с: увесь ввід-вивід процесу (файли, мережа)
}

/// Лічильники фізичного диска: прочитано, записано, простій, час запиту (100 нс)
type DiskRaw = (i64, i64, i64, i64);

pub struct Procs {
    prev: HashMap<u32, (f64, u64)>, // секунди ЦП, байти вводу-виводу
    sys: Option<(u64, u64)>,        // GetSystemTimes: простій, усього
    disks: HashMap<u32, DiskRaw>,
    disk: (f64, f64, f64),          // зайнятість найзавантаженішого диска %, читання й запис байтів/с
    hist: VecDeque<(f32, f32)>,     // ЦП %, диск %
    top_cpu: Vec<Agg>,
    top_mem: Vec<Agg>,
    count: usize,
    at: Instant,
    rows: Vec<(String, f64)>,
    mem: Option<(String, f64)>,
    hot: HashMap<String, Instant>, // процеси, що тримають ≥ procBad % ЦП, і з якого моменту безперервно
    sustained: Option<(String, u64)>, // процес, що тримає це вже довше procSustainSec: (назва, секунд)
    toasted: Option<String>,
    thr: (f64, f64, u64),
}

impl Procs {
    pub fn new() -> Procs {
        Procs { prev: HashMap::new(), sys: None, disks: HashMap::new(), disk: (0.0, 0.0, 0.0), hist: VecDeque::new(), top_cpu: vec![], top_mem: vec![], count: 0, at: Instant::now(), rows: vec![], mem: None, hot: HashMap::new(), sustained: None, toasted: None, thr: (10.0, 25.0, 60) }
    }
    /// ЦП загалом і диски: точка графіка
    fn sample_system(&mut self, dt: f64) {
        if dt > 30.0 {
            self.hist.clear(); // комп'ютер спав або картку ховали: у графіку була б діра
        }
        let mut cpu = None;
        unsafe {
            let (mut i, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
            if GetSystemTimes(Some(&mut i), Some(&mut k), Some(&mut u)).is_ok() {
                let t = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
                let cur = (t(i), t(k) + t(u)); // час ядра вже містить простій
                if let Some(p) = self.sys.filter(|p| cur.1 > p.1) {
                    cpu = Some((100.0 * (1.0 - cur.0.saturating_sub(p.0) as f64 / (cur.1 - p.1) as f64)).clamp(0.0, 100.0));
                }
                self.sys = Some(cur);
            }
        }
        let now = disk_counters();
        let (mut busy, mut rd, mut wr) = (0.0f64, 0.0f64, 0.0f64);
        for (n, c) in &now {
            if let Some(p) = self.disks.get(n) {
                busy = busy.max(disk_busy(*p, *c));
                rd += (c.0 - p.0).max(0) as f64 / dt.max(0.5);
                wr += (c.1 - p.1).max(0) as f64 / dt.max(0.5);
            }
        }
        self.disks = now;
        self.disk = (busy, rd, wr);
        if let Some(c) = cpu {
            self.hist.push_back((c as f32, busy as f32));
            while self.hist.len() > HIST {
                self.hist.pop_front();
            }
        }
    }
    fn sample(&mut self) {
        let dt = self.at.elapsed().as_secs_f64();
        self.at = Instant::now();
        self.sample_system(dt);
        let mut all: HashMap<String, Agg> = HashMap::new();
        self.count = 0;
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f64;
        let (mut cpu_by, mut mem_by): (HashMap<String, f64>, HashMap<String, f64>) = (HashMap::new(), HashMap::new());
        let mut seen = HashMap::new();
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return };
            let mut pe = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            if Process32FirstW(snap, &mut pe).is_ok() {
                loop {
                    let pid = pe.th32ProcessID;
                    let mut name = String::from_utf16_lossy(&pe.szExeFile).trim_end_matches('\0').to_string();
                    if name.to_lowercase().ends_with(".exe") {
                        name.truncate(name.len() - 4);
                    }
                    if pid != 0 {
                        self.count += 1;
                        let a = all.entry(name.clone()).or_insert_with(|| Agg { name: name.clone(), ..Default::default() });
                        a.n += 1;
                        if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                            let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
                            if GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u).is_ok() {
                                let t = |f: FILETIME| (((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64) as f64 / 1e7;
                                let cpu = t(k) + t(u);
                                let mut io = IO_COUNTERS::default();
                                let _ = GetProcessIoCounters(h, &mut io);
                                let io = io.ReadTransferCount + io.WriteTransferCount;
                                seen.insert(pid, (cpu, io));
                                if let Some(p) = self.prev.get(&pid) {
                                    if dt > 0.5 && cpu >= p.0 {
                                        let v = (cpu - p.0) / dt / cores * 100.0;
                                        *cpu_by.entry(name.clone()).or_insert(0.0) += v;
                                        a.cpu += v;
                                        a.io += io.saturating_sub(p.1) as f64 / dt;
                                    }
                                }
                            }
                            let mut pmc = PROCESS_MEMORY_COUNTERS::default();
                            pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
                            if GetProcessMemoryInfo(h, &mut pmc, pmc.cb).is_ok() {
                                *mem_by.entry(name.clone()).or_insert(0.0) += pmc.WorkingSetSize as f64;
                                a.mem += pmc.WorkingSetSize as f64;
                            }
                            let _ = CloseHandle(h);
                        }
                    }
                    if Process32NextW(snap, &mut pe).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
        self.prev = seen;
        let mut v: Vec<Agg> = all.into_values().collect();
        v.sort_by(|a, b| b.mem.total_cmp(&a.mem));
        self.top_mem = v.iter().take(TOP_MEM).cloned().collect();
        v.sort_by(|a, b| b.cpu.total_cmp(&a.cpu));
        v.truncate(TOP_CPU);
        self.top_cpu = v;
        // безперервне навантаження: ім'я лишається «гарячим», поки в кожному вимірі воно ≥ порога
        let bad = self.thr.1;
        self.hot.retain(|n, _| cpu_by.get(n).map_or(false, |v| *v >= bad));
        for (n, v) in &cpu_by {
            if *v >= bad {
                self.hot.entry(n.clone()).or_insert_with(Instant::now);
            }
        }
        self.sustained = self.hot.iter().map(|(n, t)| (n.clone(), t.elapsed().as_secs())).filter(|(_, s)| *s >= self.thr.2).max_by_key(|(_, s)| *s);
        let mut v: Vec<(String, f64)> = cpu_by.into_iter().collect();
        v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
        v.truncate(3);
        self.rows = v;
        self.mem = mem_by.into_iter().max_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
    }
}

/// Лічильники всіх фізичних дисків (без прав адміністратора: диск відкривається без доступу до даних)
fn disk_counters() -> HashMap<u32, DiskRaw> {
    let mut out = HashMap::new();
    for n in 0..16u32 {
        let p: Vec<u16> = format!("\\\\.\\PhysicalDrive{n}\0").encode_utf16().collect();
        unsafe {
            let Ok(h) = CreateFileW(PCWSTR(p.as_ptr()), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None) else { continue };
            let mut b = [0u8; 96];
            let mut ret = 0u32;
            if DeviceIoControl(h, IOCTL_DISK_PERFORMANCE, None, 0, Some(b.as_mut_ptr() as *mut _), b.len() as u32, Some(&mut ret), None).is_ok() {
                let f = |o: usize| i64::from_le_bytes(b[o..o + 8].try_into().unwrap());
                out.insert(n, (f(0), f(8), f(32), f(56))); // BytesRead, BytesWritten, IdleTime, QueryTime
            }
            let _ = CloseHandle(h);
        }
    }
    out
}

/// Частка часу між двома вимірами, коли диск був зайнятий, %
fn disk_busy(p: DiskRaw, c: DiskRaw) -> f64 {
    let dt = c.3 - p.3;
    if dt <= 0 {
        return 0.0;
    }
    (100.0 * (1.0 - (c.2 - p.2) as f64 / dt as f64)).clamp(0.0, 100.0)
}

fn size(b: f64) -> String {
    if b >= 1073741824.0 { format!("{} ГБ", num(b / 1073741824.0, 1, false)) } else { format!("{} МБ", num(b / 1048576.0, 0, false)) }
}

/// МБ/с одним числом; дрібне - як 0
fn rate(b: f64) -> String {
    let m = b / 1048576.0;
    num(m, if m < 100.0 { 1 } else { 0 }, true)
}

impl Procs {
    /// Таблиця панелі завжди на rows рядків: якщо процесів менше, решта порожня
    fn table(&self, cv: &mut Cv, (x, y, w): (f32, f32, f32), title: &str, rows: usize, list: &[Agg]) -> f32 {
        let row = 15.0f32;
        let total = 14.0 + rows as f32 * row;
        if cv.dry {
            return total;
        }
        let (c_io, c_mem, c_cpu) = (42.0f32, 48.0f32, 38.0f32);
        let head = T::new(8.5).c("#9FB6CC");
        let nm = T::new(10.0).c("#D5DEE7").trim();
        let vl = T::new(9.5).semi().c("#D5DEE7").right();
        let (x_io, x_mem, x_cpu) = (x + w - c_io, x + w - c_io - c_mem, x + w - c_io - c_mem - c_cpu);
        cv.text(&head, title, x, y, w);
        for (t, cx, cw) in [("ЦП", x_cpu, c_cpu), ("ОЗП", x_mem, c_mem), ("В/В, МБ/с", x_io - 8.0, c_io + 8.0)] {
            cv.text(&head.clone().right(), t, cx, y, cw);
        }
        cv.rect(x, y + 12.5, w, 1.0, 0.0, hex("#22FFFFFF"));
        for (i, a) in list.iter().take(rows).enumerate() {
            let ry = y + 14.0 + i as f32 * row;
            let mut n = a.name.clone();
            if a.n > 1 {
                n += &format!(" ×{}", a.n);
            }
            // скільки хвилин безперервно тримає понад procBad % ЦП
            let held = self.hot.get(&a.name).map_or(0, |t| t.elapsed().as_secs() / 60);
            let c = lcol(level(a.cpu, self.thr.0, self.thr.1)).unwrap_or("#D5DEE7");
            let hs = if held > 0 { format!("{held} хв") } else { String::new() };
            let hw = if held > 0 { cv.width(&head, &hs) + 5.0 } else { 0.0 };
            cv.text(&nm, &n, x, ry, x_cpu - x - hw);
            if held > 0 {
                cv.text(&head.clone().c(c).right(), &hs, x_cpu - hw, ry + 1.0, hw);
            }
            cv.text(&vl.clone().c(c), &format!("{}%", num(a.cpu, 1, true)), x_cpu, ry, c_cpu);
            cv.text(&vl, &size(a.mem), x_mem, ry, c_mem);
            cv.text(&vl, &rate(a.io), x_io, ry, c_io);
        }
        total
    }

    /// Графік ЦП і диска за 10 хв: спільна шкала 0-100 %, нові значення праворуч
    fn graph(&self, cv: &mut Cv, x: f32, y: f32, w: f32) -> f32 {
        let (top, h) = (31.0f32, 40.0f32);
        if cv.dry {
            return top + h + 9.0;
        }
        let (cc, dc) = ("#47A8FF", "#FFB547");
        cv.text(&T::new(11.0).semi().c("#F2F5F8"), "Навантаження за 10 хв", x, y, w);
        cv.text(&T::new(9.0).c("#9FB6CC").right(), &format!("процесів: {}", self.count), x, y + 2.0, w);
        let last = self.hist.back().copied().unwrap_or_default();
        let lt = T::new(9.5).semi();
        cv.text(&lt.clone().c(cc), &format!("ЦП {}%", num(last.0 as f64, 0, false)), x, y + 16.0, 60.0);
        cv.text(&lt.clone().c(dc), &format!("Диск {}%", num(last.1 as f64, 0, false)), x + 58.0, y + 16.0, 70.0);
        cv.text(&T::new(9.0).c("#9FB6CC").right(), &format!("читання {} · запис {} МБ/с", rate(self.disk.1), rate(self.disk.2)), x, y + 16.5, w);
        let gy = y + top;
        for k in 0..3 {
            cv.rect(x, gy + h * k as f32 / 2.0, w, 1.0, 0.0, hex("#1CFFFFFF"));
        }
        let n = self.hist.len();
        if n < 2 {
            cv.text(&T::new(9.0).c("#9FB6CC").center(), "збираю дані…", x, gy + 6.0, w);
            return top + h + 9.0;
        }
        let line = |f: &dyn Fn(&(f32, f32)) -> f32| -> Vec<(f32, f32)> { self.hist.iter().enumerate().map(|(i, v)| (x + w - w * (n - 1 - i) as f32 / (HIST - 1) as f32, gy + h * (1.0 - f(v) / 100.0))).collect() };
        let (disk, cpu) = (line(&|v| v.1), line(&|v| v.0));
        let mut area = cpu.clone();
        area.push((x + w, gy + h));
        area.push((cpu[0].0, gy + h));
        cv.poly_fill(&area, hex("#2A47A8FF"));
        cv.polyline(&disk, hex(dc), 1.2);
        cv.polyline(&cpu, hex(cc), 1.5);
        top + h + 9.0
    }
}

impl Card for Procs {
    fn key(&self) -> String {
        "procs".into()
    }
    fn title(&self) -> Option<String> {
        Some("Найважчі процеси".into())
    }
    fn warn(&self) -> u8 {
        if self.sustained.is_some() { 2 } else { 0 }
    }
    fn tick(&mut self, env: &mut Env) {
        self.thr = (env.cfg.f("procWarn", 10.0), env.cfg.f("procBad", 25.0), env.cfg.i("procSustainSec", 60).max(10) as u64);
        if env.tick % 10 == 0 || self.prev.is_empty() {
            self.sample();
            match &self.sustained {
                Some((n, secs)) if self.toasted.as_deref() != Some(n.as_str()) => {
                    let txt = format!("«{n}» тримає понад {}% ЦП уже {} с - схоже на майнер або зависання", num(self.thr.1, 0, true), secs);
                    env.log(&format!("procs: {txt}"));
                    env.toast.push(("Важкий процес".into(), txt));
                    self.toasted = Some(n.clone());
                }
                None => self.toasted = None,
                _ => {}
            }
        }
    }
    fn vcenter(&self) -> bool {
        true
    }
    fn click(&mut self, id: i32, env: &mut Env) {
        let name = if id == 3 { self.mem.as_ref().map(|m| &m.0) } else { self.rows.get(id as usize).map(|r| &r.0) };
        if let Some(n) = name {
            crate::procview::open(&env.cfg, n);
        }
    }
    /// Висота залежить лише від ширини, а не від даних
    fn details(&self, cv: &mut Cv, w: f32, _env: &Env) -> f32 {
        let (cpu, mem) = ("Найбільше процесора", "Найбільше пам'яті");
        if w >= 430.0 {
            let cw = (w - 20.0) / 2.0;
            let g = self.graph(cv, 0.0, 0.0, cw);
            let l = g + self.table(cv, (0.0, g, cw), mem, TOP_MEM, &self.top_mem);
            return l.max(self.table(cv, (cw + 20.0, 0.0, cw), cpu, TOP_CPU, &self.top_cpu));
        }
        let mut y = self.graph(cv, 0.0, 0.0, w);
        y += self.table(cv, (0.0, y, w), cpu, TOP_CPU, &self.top_cpu) + 7.0;
        y + self.table(cv, (0.0, y, w), mem, TOP_MEM, &self.top_mem)
    }
    fn content(&mut self, cv: &mut Cv, w: f32, _env: &Env) -> f32 {
        let nm = T::new(10.5);
        let vl = T::new(10.5).semi().c("#9FB6CC").right();
        let mem = T::new(9.5).op(0.8).trim();
        let row_h = cv.line_h(&nm) + 2.0;
        let total = row_h * 3.0 + 3.0 + cv.line_h(&mem);
        if cv.dry {
            return total;
        }
        for i in 0..3 {
            let y = i as f32 * row_h + 1.0;
            if let Some((n, v)) = self.rows.get(i) {
                // мало (< procWarn) - зелений, від procWarn (10%) - бурштиновий, від procBad (25%) усього ЦП - червоний; довге тримання дає ще й рамку картки
                let c = lcol(level(*v, self.thr.0, self.thr.1)).unwrap_or(OK);
                let c = if cv.hov(i as i32) { "#FFFFFF" } else { c };
                let (nt, vt) = (nm.clone().c(c), vl.clone().c(c));
                cv.text(&nt.trim(), n, 0.0, y, w - 40.0);
                cv.text(&vt, &format!("{}%", num(*v, 1, true)), 0.0, y, w);
                cv.hit(0.0, y, w, row_h, i as i32);
            }
        }
        if let Some((n, b)) = &self.mem {
            let mem = if cv.hov(3) { mem.c("#FFFFFF").op(1.0) } else { mem };
            cv.text(&mem, &format!("RAM: {} {} ГБ", n, num(b / 1073741824.0, 1, false)), 0.0, row_h * 3.0 + 3.0, w);
            cv.hit(0.0, row_h * 3.0 + 3.0, w, row_h, 3);
        }
        total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_share() {
        assert_eq!(disk_busy((0, 0, 0, 0), (0, 0, 75, 100)), 25.0);
        assert_eq!(disk_busy((0, 0, 0, 100), (0, 0, 50, 100)), 0.0);
        assert_eq!(disk_busy((0, 0, 0, 0), (0, 0, 120, 100)), 0.0);
    }

    #[test]
    fn panel_height_is_constant() {
        let mut cv = Cv::new(10, 10, 1.0);
        cv.dry = true;
        let mut p = Procs::new();
        let h = |p: &Procs, cv: &mut Cv| p.table(cv, (0.0, 0.0, 284.0), "", TOP_CPU, &p.top_cpu) + p.graph(cv, 0.0, 0.0, 284.0);
        let empty = h(&p, &mut cv);
        p.sample();
        std::thread::sleep(std::time::Duration::from_millis(700));
        p.sample();
        assert!(p.count > 5 && !p.top_cpu.is_empty() && !p.disks.is_empty() && p.hist.len() == 1); // перший вимір лише запам'ятовує лічильники
        assert_eq!(empty, h(&p, &mut cv));
    }
}
