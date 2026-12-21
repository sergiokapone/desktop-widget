// Найважчі процеси: три найбільші за навантаженням ЦП і найбільший за пам'яттю
use crate::card::*;
use crate::gfx::*;
use std::collections::HashMap;
use std::time::Instant;
use windows::Win32::Foundation::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::Threading::*;

pub struct Procs {
    prev: HashMap<u32, f64>,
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
        Procs { prev: HashMap::new(), at: Instant::now(), rows: vec![], mem: None, hot: HashMap::new(), sustained: None, toasted: None, thr: (10.0, 25.0, 60) }
    }
    fn sample(&mut self) {
        let dt = self.at.elapsed().as_secs_f64();
        self.at = Instant::now();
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
                        if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                            let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
                            if GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u).is_ok() {
                                let t = |f: FILETIME| (((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64) as f64 / 1e7;
                                let cpu = t(k) + t(u);
                                seen.insert(pid, cpu);
                                if let Some(p) = self.prev.get(&pid) {
                                    if dt > 0.5 && cpu >= *p {
                                        *cpu_by.entry(name.clone()).or_insert(0.0) += (cpu - p) / dt / cores * 100.0;
                                    }
                                }
                            }
                            let mut pmc = PROCESS_MEMORY_COUNTERS::default();
                            pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
                            if GetProcessMemoryInfo(h, &mut pmc, pmc.cb).is_ok() {
                                *mem_by.entry(name.clone()).or_insert(0.0) += pmc.WorkingSetSize as f64;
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
                // за procBad (25%) усього ЦП - червоний, за procWarn (10%) - бурштиновий; довге тримання дає ще й рамку картки
                let col = lcol(level(*v, self.thr.0, self.thr.1));
                let (nt, vt) = match col {
                    Some(c) => (nm.clone().c(c), vl.clone().c(c)),
                    None => (nm.clone(), vl.clone()),
                };
                cv.text(&nt.trim(), n, 0.0, y, w - 40.0);
                cv.text(&vt, &format!("{}%", num(*v, 1, true)), 0.0, y, w);
            }
        }
        if let Some((n, b)) = &self.mem {
            cv.text(&mem, &format!("RAM: {} {} ГБ", n, num(b / 1073741824.0, 1, false)), 0.0, row_h * 3.0 + 3.0, w);
        }
        total
    }
}
