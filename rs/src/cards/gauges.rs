// ЦП і ОЗУ: дві дугові шкали 270°, як у WPF-версії.
use crate::card::*;
use crate::gfx::*;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::SystemInformation::*;
use windows::Win32::System::Threading::GetSystemTimes;

pub struct Gauges {
    cpu: f32,
    ram: f32,
    prev: Option<(u64, u64, u64)>,
}

fn ft(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

impl Gauges {
    pub fn new() -> Gauges {
        Gauges { cpu: 0.0, ram: 0.0, prev: None }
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
    fn tick(&mut self, env: &mut Env) {
        if env.tick % 2 == 0 || self.prev.is_none() {
            self.sample();
        }
    }
    fn content(&mut self, cv: &mut Cv, w: f32, _env: &Env) -> f32 {
        let lab = T::new(10.0).c("#9FB2C4").center();
        let lh = cv.line_h(&lab);
        let h = 56.0 + lh;
        if cv.dry {
            return h;
        }
        let cw = w / 2.0;
        for (i, (label, pct)) in [("CPU", self.cpu), ("RAM", self.ram)].iter().enumerate() {
            let x0 = i as f32 * cw + (cw - 60.0) / 2.0;
            // доріжка: повна дуга 270° (0,999), значення поверх
            cv.arc(x0 + 30.0, 30.0, 24.0, 135.0, 270.0 * 0.999, hex("#33FFFFFF"), 6.0);
            let frac = (pct / 100.0).clamp(0.002, 0.999);
            let col = if *pct >= 90.0 { "#FF5A4D" } else if *pct >= 70.0 { "#FFB547" } else { "#47C97A" };
            cv.arc(x0 + 30.0, 30.0, 24.0, 135.0, 270.0 * frac, hex(col), 6.0);
            cv.text(&T::new(12.0).semi().center(), &format!("{:.0}%", pct), x0, 19.0, 60.0);
            cv.text(&lab, label, i as f32 * cw, 56.0, cw);
        }
        h
    }
}
