// Клік по процесу: Argus (якщо він є за шляхом argusPath) із назвою процесу в пошуку, а без нього - звичайний диспетчер завдань.
// Ключа «вибрати процес» немає ні в Argus, ні в диспетчері завдань. В Argus Ctrl+F з будь-якої сторінки ставить курсор у пошук і
// виділяє старий текст, тож назву вписуємо з клавіатури - і лише поки активне вікно справді належить Argus.
use crate::cfg::Cfg;
use std::path::Path;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Шлях до Argus із config.json; None - на цьому комп'ютері його немає
pub fn argus(cfg: &Cfg) -> Option<String> {
    let p = cfg.s("argusPath", "D:\\Programs\\TotalCmd\\Utility\\Argus\\Argus.exe");
    Path::new(&p).is_file().then_some(p)
}

pub fn open(cfg: &Cfg, name: &str) {
    let Some(exe) = argus(cfg) else {
        crate::shell::open_target("taskmgr");
        return;
    };
    let name = name.to_string();
    std::thread::spawn(move || {
        let file = Path::new(&exe).file_name().map(|f| f.to_string_lossy().to_lowercase()).unwrap_or_default();
        if file != "argus.exe" {
            crate::shell::open_target(&exe); // в argusPath може бути інша програма: її лише відкриваємо
            return;
        }
        let shown = argus_window(&file);
        crate::shell::open_target(&exe); // другий запуск лише виводить наявне вікно наперед
        let t = Instant::now();
        while !in_front(&file) {
            if t.elapsed() > Duration::from_secs(8) {
                return; // вікно не з'явилось: нічого не друкуємо
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // щойно запущений Argus ще будує інтерфейс
        std::thread::sleep(Duration::from_millis(if shown { 200 } else { 1200 }));
        if !in_front(&file) {
            return;
        }
        send(&[vk(VK_CONTROL, false), vk(VK_F, false), vk(VK_F, true), vk(VK_CONTROL, true)]);
        std::thread::sleep(Duration::from_millis(200));
        if !in_front(&file) {
            return;
        }
        let keys: Vec<INPUT> = name.encode_utf16().flat_map(|c| [uni(c, false), uni(c, true)]).collect();
        send(&keys);
    });
}

fn exe_of(h: HWND) -> String {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut b = [0u16; 1024];
        let mut n = b.len() as u32;
        let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, windows::core::PWSTR(b.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(p);
        if !ok {
            return String::new();
        }
        String::from_utf16_lossy(&b[..n as usize]).rsplit('\\').next().unwrap_or("").to_lowercase()
    }
}

fn in_front(file: &str) -> bool {
    let h = unsafe { GetForegroundWindow() };
    !h.is_invalid() && exe_of(h) == file
}

/// чи є вже видиме вікно Argus
fn argus_window(file: &str) -> bool {
    struct Ctx<'a>(&'a str, bool);
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> windows::core::BOOL {
        let c = &mut *(lp.0 as *mut Ctx);
        if IsWindowVisible(h).as_bool() && GetWindowTextLengthW(h) > 0 && exe_of(h) == c.0 {
            c.1 = true;
        }
        windows::core::BOOL(!c.1 as i32)
    }
    let mut c = Ctx(file, false);
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut c as *mut _ as isize));
    }
    c.1
}

fn key(k: KEYBDINPUT) -> INPUT {
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: k } }
}

fn vk(v: VIRTUAL_KEY, up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(v.0 as u32, MAPVK_VK_TO_VSC) } as u16;
    key(KEYBDINPUT { wVk: v, wScan: scan, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, ..Default::default() })
}

fn uni(c: u16, up: bool) -> INPUT {
    key(KEYBDINPUT { wScan: c, dwFlags: if up { KEYEVENTF_UNICODE | KEYEVENTF_KEYUP } else { KEYEVENTF_UNICODE }, ..Default::default() })
}

fn send(k: &[INPUT]) {
    unsafe {
        SendInput(k, std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(test)]
mod tests {
    /// Вручну: cargo test --release opens_argus -- --ignored (відкриває справжнє вікно Argus і вписує назву в пошук)
    #[test]
    #[ignore]
    fn opens_argus() {
        let mut cfg = crate::cfg::Cfg::load(std::path::Path::new("немає.json"));
        cfg.v = serde_json::json!({});
        super::open(&cfg, "explorer");
        std::thread::sleep(std::time::Duration::from_secs(5));
    }

    #[test]
    fn no_argus_no_path() {
        let mut cfg = crate::cfg::Cfg::load(std::path::Path::new("немає.json"));
        cfg.v = serde_json::json!({ "argusPath": "Z:\\немає\\Argus.exe" });
        assert_eq!(super::argus(&cfg), None);
    }
}
