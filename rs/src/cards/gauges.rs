// ЦП і ОЗУ: дві дугові шкали 270°, як у WPF-версії.
use crate::card::*;
use crate::gfx::*;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::SystemInformation::*;
use windows::Win32::System::Threading::GetSystemTimes;

pub struct Gauges {
    gpu: std::sync::Arc<std::sync::Mutex<Vec<(String, f32)>>>,
    perf: std::sync::Arc<std::sync::Mutex<Option<f32>>>, // частота ЦП, % від базової (з турбо буває понад 100)
    slow: u32, // скільки вимірів поспіль ЦП завантажений, а частота низька
    cpu: f32,
    ram: f32,
    prev: Option<(u64, u64, u64)>,
    run: Option<Run>, // фонові потоки працюють, лише поки картку показано
}

type Run = std::sync::Arc<std::sync::atomic::AtomicBool>;

fn on(r: &Run) -> bool {
    r.load(std::sync::atomic::Ordering::Relaxed)
}

fn ft(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

impl Gauges {
    pub fn new() -> Gauges {
        let gpu = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let perf = std::sync::Arc::new(std::sync::Mutex::new(None));
        Gauges { gpu, perf, slow: 0, cpu: 0.0, ram: 0.0, prev: None, run: None }
    }
    fn sample(&mut self) {
        unsafe {
            let (mut i, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
            if GetSystemTimes(Some(&mut i), Some(&mut k), Some(&mut u)).is_ok() {
                let cur = (ft(i), ft(k), ft(u));
                if let Some(p) = self.prev {
                    let di = cur.0.wrapping_sub(p.0);
                    let dt = cur.1.wrapping_sub(p.1) + cur.2.wrapping_sub(p.2);
                    if dt > 0 {
                        self.cpu = (100.0 * (1.0 - di as f32 / dt as f32)).clamp(0.0, 100.0);
                    }
                }
                self.prev = Some(cur);
            }
            let mut ms = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
            if GlobalMemoryStatusEx(&mut ms).is_ok() {
                self.ram = ms.dwMemoryLoad as f32;
            }
        }
    }
}

/// Дуга 270° із відсотком посередині, 60 x 56 px від (x, y); така сама в подробицях картки дисків
pub fn ring(cv: &mut Cv, x: f32, y: f32, pct: f32, col: &str) {
    // доріжка: повна дуга (0,999), значення поверх
    cv.arc(x + 30.0, y + 30.0, 24.0, 135.0, 270.0 * 0.999, hex("#33FFFFFF"), 6.0);
    cv.arc(x + 30.0, y + 30.0, 24.0, 135.0, 270.0 * (pct / 100.0).clamp(0.002, 0.999), hex(col), 6.0);
    cv.text(&T::new(12.0).semi().center(), &format!("{pct:.0}%"), x, y + 19.0, 60.0);
}

impl Card for Gauges {
    fn key(&self) -> String {
        "gauges".into()
    }
    fn chrome(&self) -> Chrome {
        Chrome { pad: [2.0, 6.0, 2.0, 4.0], ..Default::default() }
    }
    fn vcenter(&self) -> bool {
        true
    }
    fn sleep(&mut self) {
        if let Some(r) = self.run.take() {
            r.store(false, std::sync::atomic::Ordering::Relaxed);
        }
        self.prev = None;
        self.slow = 0;
    }
    fn tick(&mut self, env: &mut Env) {
        if self.run.is_none() {
            let r: Run = std::sync::Arc::new(true.into());
            let (g, p, r1, r2) = (self.gpu.clone(), self.perf.clone(), r.clone(), r.clone());
            std::thread::spawn(move || gpu_thread(g, r1));
            std::thread::spawn(move || perf_thread(p, r2));
            self.run = Some(r);
        }
        if env.tick % 2 == 0 || self.prev.is_none() {
            self.sample();
            let low = self.perf.lock().ok().and_then(|p| *p).map_or(false, |p| p < 70.0);
            self.slow = if low && self.cpu >= 60.0 { self.slow + 1 } else { 0 };
        }
    }
    fn content(&mut self, cv: &mut Cv, w: f32, _env: &Env) -> f32 {
        let lab = T::new(10.0).c("#9FB2C4").center();
        let lh = cv.line_h(&lab);
        let gpus = self.gpu.lock().map(|g| g.clone()).unwrap_or_default();
        let rows = if gpus.is_empty() { 1 } else { 2 };
        let row_h = 56.0 + lh;
        let grid_h = row_h * rows as f32 + 6.0 * (rows - 1) as f32;
        let perf = self.perf.lock().ok().and_then(|p| *p);
        let ft = T::new(9.0).center();
        let h = grid_h + if perf.is_some() { 2.0 + cv.line_h(&ft) } else { 0.0 };
        if cv.dry {
            return h;
        }
        let cw = w / 2.0;
        let mut items: Vec<(f32, f32, String, f32)> = vec![(0.0, 0.0, "CPU".into(), self.cpu), (1.0, 0.0, "RAM".into(), self.ram)];
        // GPU другим рядком: одна — по центру, дві — під CPU і RAM
        let n = gpus.len().min(2);
        for (i, (name, p)) in gpus.iter().take(2).enumerate() {
            let slot = if n == 1 { 0.5 } else { i as f32 };
            items.push((slot, row_h + 6.0, name.clone(), *p));
        }
        for (slot, y0, label, pct) in items.iter() {
            let (label, pct) = (label.as_str(), pct);
            let x0 = slot * cw + (cw - 60.0) / 2.0;
            let col = if *pct >= 90.0 { "#FF5A4D" } else if *pct >= 70.0 { "#FFB547" } else { "#47C97A" };
            ring(cv, x0, *y0, *pct, col);
            cv.text(&lab, label, slot * cw, y0 + 56.0, cw);
        }
        if let Some(p) = perf {
            // ≥ 3 виміри поспіль (~6 с) під навантаженням на низькій частоті: процесор обмежує себе (нагрів або живлення)
            let (txt, col) = if self.slow >= 3 { (format!("ЦП пригальмовує: {p:.0}% частоти"), WARN) } else { (format!("Частота ЦП: {p:.0}% від базової"), "#9FB2C4") };
            cv.text(&ft.c(col), &txt, 0.0, grid_h + 2.0, w);
        }
        h
    }
}

/// Частота ЦП відносно базової: звичайний лічильник Windows раз на 2 с, без драйверів і датчиків температури
fn perf_thread(out: std::sync::Arc<std::sync::Mutex<Option<f32>>>, run: Run) {
    use windows::core::w;
    use windows::Win32::System::Performance::*;
    unsafe {
        let mut q = PDH_HQUERY::default();
        if PdhOpenQueryW(None, 0, &mut q) != 0 {
            return;
        }
        let mut c = PDH_HCOUNTER::default();
        if PdhAddEnglishCounterW(q, w!("\\Processor Information(_Total)\\% Processor Performance"), 0, &mut c) != 0 {
            PdhCloseQuery(q);
            return;
        }
        PdhCollectQueryData(q);
        while on(&run) {
            std::thread::sleep(std::time::Duration::from_secs(2));
            let mut v = PDH_FMT_COUNTERVALUE::default();
            // 0x8000 = PDH_FMT_NOCAP100: не обрізати турбо на 100%
            let ok = PdhCollectQueryData(q) == 0 && PdhGetFormattedCounterValue(c, PDH_FMT(PDH_FMT_DOUBLE.0 | 0x8000), None, &mut v) == 0;
            let val = v.Anonymous.doubleValue as f32;
            if let Ok(mut o) = out.lock() {
                *o = (ok && val > 0.0).then_some(val);
            }
        }
        PdhCloseQuery(q);
    }
}

/// Фоновий збір навантаження GPU: лічильники PDH «GPU Engine» по LUID адаптера + імена з DXGI.
fn gpu_thread(out: std::sync::Arc<std::sync::Mutex<Vec<(String, f32)>>>, run: Run) {
    use windows::core::w;
    use windows::Win32::Graphics::Dxgi::*;
    use windows::Win32::System::Performance::*;
    // адаптери: (luid_low, чи дискретний)
    let mut ads: Vec<(u32, bool)> = Vec::new();
    unsafe {
        if let Ok(f) = CreateDXGIFactory1::<IDXGIFactory1>() {
            let mut i = 0;
            while let Ok(a) = f.EnumAdapters1(i) {
                i += 1;
                if let Ok(d) = a.GetDesc1() {
                    if d.VendorId == 0x1414 || (d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
                        continue;
                    }
                    ads.push((d.AdapterLuid.LowPart, d.DedicatedVideoMemory >= 512 * 1024 * 1024));
                }
            }
        }
    }
    if ads.is_empty() {
        return;
    }
    // дискретна першою
    ads.sort_by_key(|a| !a.1);
    let names: Vec<String> = if ads.len() == 1 {
        vec!["GPU".into()]
    } else {
        ads.iter().map(|a| if a.1 { "GPU".to_string() } else { "iGPU".to_string() }).collect()
    };
    while on(&run) {
        unsafe {
            let mut q = PDH_HQUERY::default();
            if PdhOpenQueryW(None, 0, &mut q) != 0 {
                return;
            }
            let mut c = PDH_HCOUNTER::default();
            if PdhAddEnglishCounterW(q, w!("\\GPU Engine(*)\\Utilization Percentage"), 0, &mut c) != 0 {
                PdhCloseQuery(q);
                return;
            }
            PdhCollectQueryData(q);
            // інстанси перечитуємо раз на ~60 с (нові процеси створюють нові інстанси)
            for _ in 0..30 {
                std::thread::sleep(std::time::Duration::from_secs(2));
                if !on(&run) {
                    break;
                }
                PdhCollectQueryData(q);
                let (mut size, mut count) = (0u32, 0u32);
                let _ = PdhGetFormattedCounterArrayW(c, PDH_FMT_DOUBLE, &mut size, &mut count, None);
                if size == 0 {
                    continue;
                }
                let mut buf = vec![0u8; size as usize + 64];
                let p = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
                if PdhGetFormattedCounterArrayW(c, PDH_FMT_DOUBLE, &mut size, &mut count, Some(p)) != 0 {
                    continue;
                }
                // сума по (luid, тип двигуна), максимум по типах — як у Диспетчері завдань
                let mut sums: std::collections::HashMap<(u32, String), f64> = std::collections::HashMap::new();
                for k in 0..count as usize {
                    let it = &*p.add(k);
                    let name = it.szName.to_string().unwrap_or_default();
                    let low = name.find("luid_0x").and_then(|i| {
                        let r = &name[i + 7..];
                        let r = &r[r.find("_0x")? + 3..];
                        u32::from_str_radix(&r[..r.find('_').unwrap_or(r.len())], 16).ok()
                    });
                    let et = name.rfind("engtype_").map(|i| name[i + 8..].to_string()).unwrap_or_default();
                    if let Some(l) = low {
                        *sums.entry((l, et)).or_insert(0.0) += it.FmtValue.Anonymous.doubleValue;
                    }
                }
                let res: Vec<(String, f32)> = ads
                    .iter()
                    .zip(names.iter())
                    .map(|(a, n)| {
                        let m = sums.iter().filter(|((l, _), _)| *l == a.0).map(|(_, v)| *v).fold(0.0, f64::max);
                        (n.clone(), (m as f32).clamp(0.0, 100.0))
                    })
                    .collect();
                if let Ok(mut g) = out.lock() {
                    *g = res;
                }
            }
            PdhCloseQuery(q);
        }
    }
}
