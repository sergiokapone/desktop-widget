// Батарея ноутбука: значок із заповненням, відсоток, стан. Картки немає на ПК без батареї.
use crate::card::*;
use crate::gfx::*;
use std::ffi::c_void;
use windows::core::PCWSTR;
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Power::*;
use windows::Win32::System::IO::DeviceIoControl;

fn ioc(h: HANDLE, code: u32, inp: &[u8], out: &mut [u8]) -> bool {
    let mut ret = 0u32;
    unsafe { DeviceIoControl(h, code, Some(inp.as_ptr() as *const c_void), inp.len() as u32, Some(out.as_mut_ptr() as *mut c_void), out.len() as u32, Some(&mut ret), None).is_ok() }
}

/// Рядки «Залишилось / Витрата / Ємність / Напруга» через батарейний клас (аналог WMI BatteryStatus)
fn battery_info() -> Option<String> {
    unsafe {
        let guid = windows::core::GUID::from_u128(0x72631e54_78a4_11d0_bcf7_00aa00b7b32a);
        let set = SetupDiGetClassDevsW(Some(&guid), None, None, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE).ok()?;
        let mut ifd = SP_DEVICE_INTERFACE_DATA { cbSize: std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32, ..Default::default() };
        let mut res = None;
        if SetupDiEnumDeviceInterfaces(set, None, &guid, 0, &mut ifd).is_ok() {
            let mut need = 0u32;
            let _ = SetupDiGetDeviceInterfaceDetailW(set, &ifd, None, 0, Some(&mut need), None);
            let mut buf = vec![0u8; need as usize + 8];
            let det = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            (*det).cbSize = if cfg!(target_pointer_width = "64") { 8 } else { 6 };
            if SetupDiGetDeviceInterfaceDetailW(set, &ifd, Some(det), need, None, None).is_ok() {
                let path = PCWSTR((*det).DevicePath.as_ptr());
                if let Ok(h) = CreateFileW(path, 0xC000_0000, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None) {
                    res = read_battery(h);
                    let _ = CloseHandle(h);
                }
            }
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
        res
    }
}

fn read_battery(h: HANDLE) -> Option<String> {
    let u = |b: &[u8], o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
    let mut tag = [0u8; 4];
    if !ioc(h, 0x0029_4040, &0u32.to_le_bytes(), &mut tag) {
        return None;
    }
    let tag = u32::from_le_bytes(tag);
    let mut q = [0u8; 12];
    q[0..4].copy_from_slice(&tag.to_le_bytes());
    let mut info = [0u8; 40];
    let full = if ioc(h, 0x0029_4044, &q, &mut info) { u(&info, 16) as f64 } else { 0.0 };
    let mut w = [0u8; 20];
    w[0..4].copy_from_slice(&tag.to_le_bytes());
    let mut st = [0u8; 16];
    if !ioc(h, 0x0029_404C, &w, &mut st) {
        return None;
    }
    let (state, cap, volt, rate) = (u(&st, 0), u(&st, 4) as f64, u(&st, 8), (u(&st, 12) as i32).unsigned_abs() as f64);
    let (charging, discharging) = (state & 4 != 0, state & 2 != 0);
    let mut lines: Vec<String> = Vec::new();
    if rate > 0.0 && (charging || discharging) {
        if charging && full > 0.0 {
            if let Some(s) = fmt_span((full - cap) / rate * 60.0) {
                lines.push(format!("До повного: {s}"));
            }
        } else if discharging {
            if let Some(s) = fmt_span(cap / rate * 60.0) {
                lines.push(format!("Залишилось: {s}"));
            }
        }
        lines.push(format!("{}: {} Вт", if charging { "Заряд" } else { "Витрата" }, num(rate / 1000.0, 1, false)));
    }
    if full > 0.0 {
        lines.push(format!("Ємність: {} / {} Вт·год", num(cap / 1000.0, 1, false), num(full / 1000.0, 1, false)));
    }
    if volt != 0 && volt != 0xFFFF_FFFF {
        lines.push(format!("Напруга: {} В", num(volt as f64 / 1000.0, 1, false)));
    }
    Some(lines.join("\n"))
}

pub struct Battery {
    present: bool,
    pct: i32, // -1 невідомо
    online: bool,
    charging: bool,
    remain: u32, // сек, u32::MAX невідомо
    warn: u8,
    info: String,
}

impl Battery {
    pub fn new() -> Battery {
        Battery { present: false, pct: -1, online: false, charging: false, remain: u32::MAX, warn: 0, info: String::new() }
    }
}

impl Card for Battery {
    fn key(&self) -> String {
        "battery".into()
    }
    fn vcenter(&self) -> bool {
        true
    }
    fn visible(&self) -> bool {
        self.present
    }
    fn warn(&self) -> u8 {
        self.warn
    }
    fn tick(&mut self, env: &mut Env) {
        if env.horiz && self.present && env.tick % 5 == 0 {
            if let Some(t) = battery_info() {
                self.info = t;
            }
        }
        unsafe {
            let mut sps = SYSTEM_POWER_STATUS::default();
            if GetSystemPowerStatus(&mut sps).is_ok() {
                self.present = sps.BatteryFlag & 128 == 0 && sps.BatteryFlag != 255;
                self.pct = if sps.BatteryLifePercent <= 100 { sps.BatteryLifePercent as i32 } else { -1 };
                self.online = sps.ACLineStatus == 1;
                self.charging = sps.BatteryFlag & 8 != 0;
                self.remain = sps.BatteryLifeTime;
                let (low, wr) = (env.cfg.i("batLow", 20) as f64, env.cfg.i("batWarn", 50));
                let _ = wr;
                let p = self.pct as f64;
                self.warn = if self.pct < 0 || self.charging || self.online { 0 } else if p <= low { 2 } else if p <= low * 1.5 { 1 } else { 0 };
            }
        }
    }
    fn content(&mut self, cv: &mut Cv, w: f32, env: &Env) -> f32 {
        let tp = T::new(22.0).light().right();
        let tt = T::new(10.0).op(0.8).right();
        let h = (cv.line_h(&tp) + cv.line_h(&tt)).max(22.0);
        let ti = T::new(10.0).op(0.85).wrap();
        let show_info = env.horiz && !self.info.is_empty();
        let info_h = if show_info { 6.0 + cv.measure(&ti, &self.info, w).1 } else { 0.0 };
        if cv.dry {
            return h + info_h;
        }
        if show_info {
            cv.text(&ti, &self.info, 0.0, h + 6.0, w);
        }
        let y0 = (h - 22.0) / 2.0;
        // значок 40x22
        cv.rect_line(0.0, y0, 37.0, 22.0, 3.0, hex("#E6EDF3"), 1.5);
        cv.rect4(37.0, y0 + 6.5, 3.0, 9.0, [0.0, 2.0, 2.0, 0.0], hex("#E6EDF3"));
        let frac = if self.pct < 0 { 0.0 } else { (self.pct as f32 / 100.0).min(1.0) };
        let fw = (31.0 * frac).max(1.0);
        let batwarn = env.cfg.i("batWarn", 50);
        let batlow = env.cfg.i("batLow", 20);
        let fill = if self.charging {
            "#47A8FF"
        } else if self.pct < 0 {
            "#8A97A6"
        } else if self.pct as i64 <= batlow {
            "#FF5A4D"
        } else if self.pct as i64 <= batwarn {
            "#FFB547"
        } else {
            "#47C97A"
        };
        cv.rect(3.0, y0 + 3.0, fw, 16.0, 1.5, hex(fill));
        if self.online || self.charging {
            // блискавка 9x16 по центру значка
            let pts: Vec<(f32, f32)> = [(7.0, 0.0), (0.0, 9.0), (4.5, 9.0), (3.0, 16.0), (11.0, 6.0), (6.5, 6.0), (9.0, 0.0)].iter().map(|(x, y)| (16.5 + x * 9.0 / 11.0, y0 + 3.0 + y)).collect();
            cv.poly_fill(&pts, hex("#FFFFFF"));
            cv.poly_line_closed(&pts, hex("#1B2733"), 0.8);
        }
        let ptxt = if self.pct < 0 { "--%".to_string() } else { format!("{}%", self.pct) };
        let text = if self.charging {
            "Заряджається".to_string()
        } else if self.online {
            "Від мережі".to_string()
        } else if self.remain != u32::MAX && self.remain > 0 {
            format!("Від батареї · {} год {:02} хв", self.remain / 3600, (self.remain % 3600) / 60)
        } else {
            "Від батареї".to_string()
        };
        let x = 40.0 + 8.0;
        cv.text(&tp, &ptxt, x, 0.0, w - x);
        cv.text(&tt, &text, x - 40.0, cv.line_h(&tp), w - x + 40.0);
        h + info_h
    }
}
