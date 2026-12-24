// Зараз грає: системна медіапанель Windows (власний WinRT-потік, без PowerShell) і AIMP (власний Remote API)
use crate::card::*;
use crate::gfx::*;
use base64::Engine;
use chrono::{DateTime, Local};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use tiny_skia as sk;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Memory::*;
use windows::Win32::UI::WindowsAndMessaging::*;

// ---------------------------------------------------------------- AIMP Remote API
const WM_AIMP_COMMAND: u32 = 0x400 + 0x75;
const WM_AIMP_PROPERTY: u32 = 0x400 + 0x77;

fn aimp_wnd() -> Option<HWND> {
    unsafe { FindWindowW(w!("AIMP2_RemoteInfo"), w!("AIMP2_RemoteInfo")).ok() }
}
fn aimp_prop(p: usize) -> i32 {
    let Some(h) = aimp_wnd() else { return -1 };
    let mut r = 0usize;
    unsafe {
        if SendMessageTimeoutW(h, WM_AIMP_PROPERTY, WPARAM(p), LPARAM(0), SMTO_ABORTIFHUNG, 300, Some(&mut r)).0 == 0 {
            return -1;
        }
    }
    r as i32
}
/// мультимедійна клавіша (браузер може обробити її, навіть коли SMTC повідомляє «наступний/попередній недоступний»)
fn media_key(vk: u8) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{keybd_event, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP};
    unsafe {
        keybd_event(vk, 0, KEYEVENTF_EXTENDEDKEY, 0);
        keybd_event(vk, 0, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP, 0);
    }
}
fn aimp_seek(ms: i64) {
    if let Some(h) = aimp_wnd() {
        let mut r = 0usize;
        unsafe {
            let _ = SendMessageTimeoutW(h, WM_AIMP_PROPERTY, WPARAM(0x20 | 1), LPARAM(ms as isize), SMTO_ABORTIFHUNG, 300, Some(&mut r));
        }
    }
}
fn aimp_cmd(c: usize) {
    if let Some(h) = aimp_wnd() {
        unsafe {
            let _ = PostMessageW(Some(h), WM_AIMP_COMMAND, WPARAM(c), LPARAM(0));
        }
    }
}
/// [альбом, виконавець, дата, файл, жанр, назва, тривалість мс]
fn aimp_info() -> Option<[String; 7]> {
    unsafe {
        let h = OpenFileMappingW(FILE_MAP_READ.0, false, w!("AIMP2_RemoteInfo")).ok()?;
        let v = MapViewOfFile(h, FILE_MAP_READ, 0, 0, 2048);
        if v.Value.is_null() {
            let _ = CloseHandle(h);
            return None;
        }
        let b = std::slice::from_raw_parts(v.Value as *const u8, 2048);
        let i32at = |o: usize| i32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        let mut res: [String; 7] = Default::default();
        let mut ok = i32at(4) != 0;
        if ok {
            let dur = i32at(16);
            let mut pos = 88usize;
            for i in 0..6 {
                let n = i32at(40 + 4 * i);
                if n < 0 || pos + 2 * n as usize > 2048 {
                    ok = false;
                    break;
                }
                let u: Vec<u16> = (0..n as usize).map(|k| u16::from_le_bytes([b[pos + 2 * k], b[pos + 2 * k + 1]])).collect();
                res[i] = String::from_utf16_lossy(&u);
                pos += 2 * n as usize;
            }
            res[6] = dur.to_string();
        }
        let _ = UnmapViewOfFile(v);
        let _ = CloseHandle(h);
        if ok {
            Some(res)
        } else {
            None
        }
    }
}

fn hms(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// що зараз грає: (джерело - ім'я програми або AUMID, назва треку); для кнопки «Перейти до програми»
static NOW: std::sync::Mutex<(String, String)> = std::sync::Mutex::new((String::new(), String::new()));

fn set_now(app: &str, title: &str) {
    if let Ok(mut n) = NOW.lock() {
        *n = (app.to_string(), title.to_string());
    }
}

/// ім'я exe програми за AUMID із системної медіапанелі
fn exe_of(app: &str) -> String {
    let full = app.to_lowercase();
    for (k, v) in [("vivaldi", "vivaldi.exe"), ("chrome", "chrome.exe"), ("msedge", "msedge.exe"), ("edge", "msedge.exe"), ("firefox", "firefox.exe"), ("spotify", "spotify.exe"), ("aimp", "aimp.exe"), ("opera", "opera.exe"), ("brave", "brave.exe")] {
        if full.contains(k) {
            return v.to_string();
        }
    }
    let a = full.rsplit('!').next().unwrap_or(&full);
    let a = a.strip_suffix(".exe").unwrap_or(a).rsplit('.').next().unwrap_or("").to_string();
    format!("{a}.exe")
}

fn is_browser_exe(exe: &str) -> bool {
    matches!(exe, "vivaldi.exe" | "chrome.exe" | "msedge.exe" | "firefox.exe" | "opera.exe" | "brave.exe")
}

/// Виводить на передній план вікно програми, що грає: спершу те, у чиєму заголовку є назва треку (вкладка браузера), інакше будь-яке головне вікно
pub fn focus_player() {
    if let Some((h, _)) = find_player() {
        unsafe {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            let _ = SetForegroundWindow(h);
        }
    }
}

/// Вікно програми, що грає: (вікно, true якщо знайдено саме за назвою треку в заголовку - вкладка браузера)
fn find_player() -> Option<(HWND, bool)> {
    let c = scan_player()?;
    c.best.map(|h| (h, true)).or(c.any.map(|h| (h, false)))
}

struct Scan {
    best: Option<HWND>,
    any: Option<HWND>,
    all: Vec<(HWND, String)>, // усі вікна програми, що грає (у браузері й PWA їх може бути кілька)
}

fn scan_player() -> Option<Scan> {
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    let (app, title) = NOW.lock().map(|n| n.clone()).unwrap_or_default();
    if app.is_empty() {
        return None;
    }
    let exe = exe_of(&app);
    let title = title.to_lowercase();
    struct Ctx {
        exe: String,
        title: String,
        best: Option<HWND>,
        any: Option<HWND>,
        all: Vec<(HWND, String)>,
        // запасний пошук серед вікон браузерів за назвою треку (для PWA з нестандартним AUMID, напр. MSIX)
        fb_best: Option<HWND>,
        fb_all: Vec<(HWND, String)>,
    }
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> windows::core::BOOL {
        let c = &mut *(lp.0 as *mut Ctx);
        if !IsWindowVisible(h).as_bool() || GetWindow(h, GW_OWNER).map_or(false, |o| !o.is_invalid()) || GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0 {
            return windows::core::BOOL(1);
        }
        let mut buf = [0u16; 512];
        let n = GetWindowTextW(h, &mut buf) as usize;
        if n == 0 {
            return windows::core::BOOL(1);
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let Ok(ph) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return windows::core::BOOL(1) };
        let mut path = [0u16; 520];
        let mut len = path.len() as u32;
        let ok = QueryFullProcessImageNameW(ph, PROCESS_NAME_WIN32, windows::core::PWSTR(path.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(ph);
        if ok {
            let p = String::from_utf16_lossy(&path[..len as usize]).to_lowercase();
            let proc_exe = p.rsplit('\\').next().unwrap_or("");
            let wtitle = String::from_utf16_lossy(&buf[..n]);
            let has_title = !c.title.is_empty() && wtitle.to_lowercase().contains(&c.title);
            if proc_exe == c.exe.as_str() {
                c.any.get_or_insert(h);
                c.all.push((h, wtitle));
                if has_title && c.best.is_none() {
                    c.best = Some(h);
                }
            } else if c.exe != "aimp.exe" && has_title && is_browser_exe(proc_exe) {
                c.fb_best.get_or_insert(h);
                c.fb_all.push((h, wtitle));
            }
        }
        windows::core::BOOL(1)
    }
    let mut ctx = Ctx { exe, title, best: None, any: None, all: vec![], fb_best: None, fb_all: vec![] };
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    if ctx.all.is_empty() && !ctx.fb_all.is_empty() {
        return Some(Scan { best: ctx.fb_best, any: ctx.fb_best, all: ctx.fb_all });
    }
    Some(Scan { best: ctx.best, any: ctx.any, all: ctx.all })
}

/// Назви вкладок вікна браузера (UI Automation) - видно й фонові вкладки
fn tab_names(h: HWND) -> Vec<String> {
    use windows::Win32::System::Com::*;
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Accessibility::*;
    let mut v = vec![];
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let Ok(ui) = CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER) else { return v };
        let Ok(root) = ui.ElementFromHandle(h) else { return v };
        let Ok(cond) = ui.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_TabItemControlTypeId.0)) else { return v };
        let Ok(all) = root.FindAll(TreeScope_Descendants, &cond) else { return v };
        for i in 0..all.Length().unwrap_or(0) {
            if let Ok(n) = all.GetElement(i).and_then(|e| e.CurrentName()) {
                v.push(n.to_string());
            }
        }
    }
    v
}

fn is_yt_url(u: &str) -> bool {
    let host = u.split('/').nth(2).unwrap_or("").to_lowercase();
    if !(host == "youtu.be" || host == "youtube.com" || host.ends_with(".youtube.com")) {
        return false;
    }
    let path = u.split('/').nth(3).unwrap_or("").to_lowercase();
    !path.starts_with("live_chat")
}

/// Точна адреса YouTube із UIA Document-елемента вікна (працює і в PWA без адресного рядка, і в активній вкладці браузера)
fn doc_yt_url(h: HWND, title_lc: &str, title_matched: bool) -> Option<String> {
    use windows::core::Interface;
    use windows::Win32::System::Com::*;
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Accessibility::*;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let ui: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let root = ui.ElementFromHandle(h).ok()?;
        let cond = ui.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_DocumentControlTypeId.0)).ok()?;
        let all = root.FindAll(TreeScope_Descendants, &cond).ok()?;
        let mut fallback = None;
        for i in 0..all.Length().ok()? {
            let Ok(el) = all.GetElement(i) else { continue };
            let Ok(pat) = el.GetCurrentPattern(UIA_ValuePatternId) else { continue };
            let Ok(vp) = pat.cast::<IUIAutomationValuePattern>() else { continue };
            let Ok(v) = vp.CurrentValue() else { continue };
            let v = v.to_string();
            let v = v.trim();
            if !v.starts_with("http") || !is_yt_url(v) {
                continue;
            }
            let dn = el.CurrentName().map(|n| n.to_string().to_lowercase()).unwrap_or_default();
            if !title_lc.is_empty() && dn.contains(title_lc) {
                return Some(v.to_string());
            }
            if title_matched && fallback.is_none() && (v.contains("/watch") || v.contains("/shorts/") || v.contains("/live/") || v.contains("youtu.be/")) {
                fallback = Some(v.to_string());
            }
        }
        fallback
    }
}

/// Чи грає зараз YouTube: перевіряємо вікно (активна вкладка або PWA без вкладок), UIA-документ і фонові вкладки браузера.
/// Повертає (чиста назва відео, точна адреса якщо вдалось прочитати)
fn yt_probe() -> Option<(String, Option<String>)> {
    let (app, title) = NOW.lock().map(|n| n.clone()).unwrap_or_default();
    let clean = title.trim().to_string();
    let tl = clean.to_lowercase();
    if tl.is_empty() || exe_of(&app) == "aimp.exe" {
        return None;
    }
    let sc = scan_player()?;
    // 1. Активна вкладка або вікно PWA (у PWA немає панелі вкладок, але заголовок вікна й UIA Document містять відео)
    for (h, wt) in &sc.all {
        let wtl = wt.to_lowercase();
        if wtl.contains(&tl) {
            if let Some(url) = doc_yt_url(*h, &tl, true) {
                return Some((clean, Some(url)));
            }
            if wtl.contains("youtube") {
                let url = url_from_window(*h).filter(|u| is_yt_url(u));
                return Some((clean, url));
            }
        }
    }
    // 2. PWA зі скороченим заголовком або фонові вкладки звичайного вікна браузера
    for (h, _) in &sc.all {
        if let Some(url) = doc_yt_url(*h, &tl, false) {
            return Some((clean, Some(url)));
        }
        for name in tab_names(*h) {
            let nl = name.to_lowercase();
            if nl.contains(&tl) && nl.contains("youtube") {
                let active = sc.best == Some(*h);
                let url = if active { url_from_window(*h).filter(|u| is_yt_url(u)) } else { None };
                return Some((clean, url));
            }
        }
    }
    None
}

// ---------------------------------------------------------------- завантаження через yt-dlp
/// Адреса сторінки з адресного рядка вікна браузера (UI Automation); None, якщо не знайдено
fn url_from_window(h: HWND) -> Option<String> {
    use windows::core::Interface;
    use windows::Win32::System::Com::*;
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Accessibility::*;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let ui: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let root = ui.ElementFromHandle(h).ok()?;
        let cond = ui.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_EditControlTypeId.0)).ok()?;
        let all = root.FindAll(TreeScope_Descendants, &cond).ok()?;
        for i in 0..all.Length().ok()? {
            let Ok(el) = all.GetElement(i) else { continue };
            let Ok(pat) = el.GetCurrentPattern(UIA_ValuePatternId) else { continue };
            let Ok(vp) = pat.cast::<IUIAutomationValuePattern>() else { continue };
            let Ok(v) = vp.CurrentValue() else { continue };
            let v = v.to_string();
            let v = v.trim();
            if v.contains(' ') || v.is_empty() {
                continue;
            }
            let full = if v.starts_with("http") { v.to_string() } else { format!("https://{v}") };
            if regex::Regex::new(r"^https?://[\w.-]+\.[a-z]{2,}(/|$)").map_or(false, |r| r.is_match(&full)) {
                return Some(full);
            }
        }
        None
    }
}

fn default_dl_dir(env: &Env) -> String {
    let d = env.cfg.s("downloadDir", "");
    if !d.is_empty() {
        return d;
    }
    // справжня «Відео» Windows (FOLDERID_Videos, може бути переміщена на інший диск) (може бути переміщена на інший диск), а не вигадана
    unsafe {
        use windows::Win32::UI::Shell::{FOLDERID_Videos, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None) {
            let r = p.to_string().ok();
            windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
            if let Some(r) = r {
                return r;
            }
        }
    }
    format!("{}\\Videos", std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\".into()))
}

/// Вибір теки через системне вікно
fn pick_folder(hwnd: HWND, start: &str) -> Option<String> {
    use windows::Win32::UI::Shell::*;
    let _ = start;
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        let mut name = [0u16; 260];
        let title = w!("Куди скачувати");
        let bi = BROWSEINFOW { hwndOwner: hwnd, pszDisplayName: windows::core::PWSTR(name.as_mut_ptr()), lpszTitle: title, ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE, ..Default::default() };
        let pidl = SHBrowseForFolderW(&bi);
        if pidl.is_null() {
            return None;
        }
        let mut path = [0u16; 260];
        let ok = SHGetPathFromIDListW(pidl, &mut path).as_bool();
        windows::Win32::System::Com::CoTaskMemFree(Some(pidl as *const _));
        if ok {
            let n = path.iter().position(|&c| c == 0).unwrap_or(0);
            Some(String::from_utf16_lossy(&path[..n]))
        } else {
            None
        }
    }
}

/// Меню «Скачати»: 1 відео, 2 аудіо, 3 змінити теку; повертає вибране
fn download_menu(hwnd: HWND, dir: &str) -> usize {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return 0 };
        let items: [(usize, String); 3] = [(1, "Скачати відео (mp4)".into()), (2, "Скачати аудіо (mp3)".into()), (3, format!("Папка: {}  — змінити…", dir.replace('&', "&&")))];
        for (id, t) in &items {
            let w: Vec<u16> = t.encode_utf16().chain(Some(0)).collect();
            let _ = AppendMenuW(m, MF_STRING, *id, PCWSTR(w.as_ptr()));
            if *id == 2 {
                let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
            }
        }
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let r = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, Some(0), hwnd, None);
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(m);
        r.0 as usize
    }
}

/// Усі yt-dlp.exe з PATH. Перевага тому, що поруч має yt-dlp.conf (налаштований користувачем), інакше найновішому за датою:
/// у PATH часто є ще й старий pip-овий yt-dlp, який дає 403 від YouTube
fn ytdlp_candidates() -> &'static Vec<std::path::PathBuf> {
    static C: std::sync::OnceLock<Vec<std::path::PathBuf>> = std::sync::OnceLock::new();
    C.get_or_init(|| {
        let mut v: Vec<std::path::PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).map(|d| d.join("yt-dlp.exe")).filter(|f| f.is_file()).collect()).unwrap_or_default();
        v.sort_by_key(|f| {
            let conf = f.with_file_name("yt-dlp.conf").is_file();
            let t = std::fs::metadata(f).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
            (!conf, std::cmp::Reverse(t))
        });
        v
    })
}

fn have_ytdlp() -> bool {
    !ytdlp_candidates().is_empty()
}

/// yt-dlp для запуску: ключ ytdlpPath у config.json, інакше найкращий із PATH
fn ytdlp_exe(env: &Env) -> std::path::PathBuf {
    let c = env.cfg.s("ytdlpPath", "");
    if !c.is_empty() && std::path::Path::new(&c).is_file() {
        return c.into();
    }
    ytdlp_candidates().first().cloned().unwrap_or_else(|| "yt-dlp".into())
}

static DL_BUSY: AtomicBool = AtomicBool::new(false);

fn start_download(env: &mut Env, audio: bool) {
    if DL_BUSY.swap(true, Ordering::SeqCst) {
        env.toast.push(("Скачування".into(), "Попереднє ще триває".into()));
        return;
    }
    env.toast.push(("Скачування".into(), "Починаю…".into()));
    let (app, _) = NOW.lock().map(|n| n.clone()).unwrap_or_default();
    if app.is_empty() || exe_of(&app) == "aimp.exe" {
        env.toast.push(("Скачати".into(), "Скачування працює лише для YouTube у браузері".into()));
        DL_BUSY.store(false, Ordering::SeqCst);
        return;
    }
    let dir = default_dl_dir(env);
    let _ = std::fs::create_dir_all(&dir);
    let exe = ytdlp_exe(env);
    env.spawn("media|dl", move || {
        struct Free;
        impl Drop for Free {
            fn drop(&mut self) {
                DL_BUSY.store(false, Ordering::SeqCst);
            }
        }
        let _free = Free;
        // YouTube підтверджено вкладкою; точна адреса - якщо вкладка активна, інакше пошук YouTube за назвою вкладки
        let Some((q, url)) = yt_probe() else {
            return Err("Грає не YouTube (вкладку не знайдено) — скачування лише з YouTube".into());
        };
        let target = url.unwrap_or_else(|| format!("ytsearch1:{q}"));
        let mut args: Vec<String> = vec!["--no-playlist".into(), "--encoding".into(), "utf-8".into(), "-P".into(), dir.clone(), "-o".into(), "%(title)s.%(ext)s".into(), "--print".into(), "after_move:filepath".into()];
        if audio {
            args.extend(["-x", "--audio-format", "mp3", "--embed-metadata"].map(String::from));
        } else {
            args.extend(["-f", "bv*+ba/b", "--merge-output-format", "mp4"].map(String::from));
        }
        args.push(target);
        let mut c = std::process::Command::new(&exe);
        c.args(&args);
        std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000);
        let out = c.output().map_err(|e| format!("yt-dlp не запускається: {e}"))?;
        let so = String::from_utf8_lossy(&out.stdout);
        if out.status.success() {
            let f = so.lines().last().unwrap_or("").trim().to_string();
            Ok(f)
        } else {
            let e = String::from_utf8_lossy(&out.stderr);
            Err(e.lines().last().unwrap_or("помилка").to_string())
        }
    });
}

fn app_label(a: &str) -> String {
    let a = a.rsplit('!').next().unwrap_or(a);
    let a = a.strip_suffix(".exe").unwrap_or(a);
    let a = a.rsplit('.').next().unwrap_or(a);
    let l = a.to_lowercase();
    if l == "chrome" {
        "Chrome".into()
    } else if l == "msedge" {
        "Edge".into()
    } else if l == "firefox" {
        "Firefox".into()
    } else if l.starts_with("spotify") {
        "Spotify".into()
    } else if l.starts_with("aimp") {
        "AIMP".into()
    } else {
        cap(a)
    }
}


// ---------------------------------------------------------------- WinRT: системна медіапанель (SMTC)
fn smtc_loop(stop: &AtomicBool, cmds: &std::sync::mpsc::Receiver<String>, emit: &dyn Fn(String)) -> Result<(), String> {
    use windows::Media::Control::*;
    use windows::Storage::Streams::DataReader;
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
    let e = |x: windows::core::Error| x.message();
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
    let mgr = GlobalSystemMediaTransportControlsSessionManager::RequestAsync().map_err(e)?.get().map_err(e)?;
    let (mut last, mut art_key, mut art_try, mut tries) = (String::new(), String::new(), String::new(), 0);
    while !stop.load(Ordering::Relaxed) {
        let sess = mgr.GetCurrentSession().ok();
        while let Ok(c) = cmds.try_recv() {
            if sess.is_none() && (c == "next" || c == "prev") {
                media_key(if c == "next" { 0xB0 } else { 0xB1 });
                emit(serde_json::json!({ "log": format!("media {c}: немає сесії SMTC, надіслано мультимедійну клавішу") }).to_string());
            }
            if let Some(s) = &sess {
                if let Some(ms) = c.strip_prefix("seek:").and_then(|v| v.parse::<i64>().ok()) {
                    let _ = s.TryChangePlaybackPositionAsync(ms * 10_000).and_then(|o| o.get());
                    continue;
                }
                // браузери (Vivaldi) часто віддають «наступний/попередній недоступний», хоча на самій сторінці вони є: якщо SMTC відмовив - шлемо мультимедійну клавішу
                let log = |m: String| emit(serde_json::json!({ "log": m }).to_string());
                let ctl = s.GetPlaybackInfo().ok().and_then(|x| x.Controls().ok());
                match c.as_str() {
                    "toggle" => {
                        let r = s.TryTogglePlayPauseAsync().and_then(|o| o.get());
                        log(format!("media toggle: {r:?}"));
                    }
                    "next" => {
                        let en = ctl.as_ref().and_then(|c| c.IsNextEnabled().ok()).unwrap_or(false);
                        // «увімкнено» - просимо SMTC; «недоступно» (браузери брешуть) або відмова - шлемо мультимедійну клавішу
                        let ok = en && s.TrySkipNextAsync().and_then(|o| o.get()).unwrap_or(false);
                        if !ok {
                            media_key(0xB0);
                        }
                        log(format!("media next: enabled={en} smtc_ok={ok} key={}", !ok));
                    }
                    _ => {
                        let en = ctl.as_ref().and_then(|c| c.IsPreviousEnabled().ok()).unwrap_or(false);
                        let ok = en && s.TrySkipPreviousAsync().and_then(|o| o.get()).unwrap_or(false);
                        if !ok {
                            media_key(0xB1);
                        }
                        log(format!("media prev: enabled={en} smtc_ok={ok} key={}", !ok));
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
        }
        let mut props = None;
        let j = match &sess {
            None => serde_json::json!({ "on": false }),
            Some(s) => match s.TryGetMediaPropertiesAsync().and_then(|o| o.get()) {
                Ok(p) => {
                    let pb = s.GetPlaybackInfo().ok();
                    let ctl = pb.as_ref().and_then(|x| x.Controls().ok());
                    let playing = pb.as_ref().and_then(|x| x.PlaybackStatus().ok()) == Some(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing);
                    // позиція/тривалість у мс (позиція - знімок на мить LastUpdatedTime, тому на ходу додаємо минулий час)
                    let (mut tpos, mut tdur) = (-1i64, -1i64);
                    if let Ok(tl) = s.GetTimelineProperties() {
                        let ms = |d: windows::Foundation::TimeSpan| d.Duration / 10_000;
                        let start = tl.StartTime().map(ms).unwrap_or(0);
                        let end = tl.EndTime().map(ms).unwrap_or(0);
                        let mut pos = tl.Position().map(ms).unwrap_or(0);
                        if playing {
                            if let Ok(lu) = tl.LastUpdatedTime() {
                                let now_ft = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0) + 11_644_473_600_000) * 10_000;
                                let el = (now_ft - lu.UniversalTime) / 10_000;
                                if (0..6 * 3_600_000).contains(&el) {
                                    pos += el;
                                }
                            }
                        }
                        if end - start > 1000 {
                            tdur = end - start;
                            tpos = (pos - start).clamp(0, tdur);
                        }
                    }
                    let j = serde_json::json!({
                        "tpos": tpos,
                        "tdur": tdur,
                        "on": true,
                        "app": s.SourceAppUserModelId().map(|x| x.to_string()).unwrap_or_default(),
                        "title": p.Title().map(|x| x.to_string()).unwrap_or_default(),
                        "artist": p.Artist().map(|x| x.to_string()).unwrap_or_default(),
                        "playing": playing,
                        "next": ctl.as_ref().and_then(|c| c.IsNextEnabled().ok()).unwrap_or(false),
                        "prev": ctl.as_ref().and_then(|c| c.IsPreviousEnabled().ok()).unwrap_or(false),
                    });
                    props = Some(p);
                    j
                }
                Err(_) => {
                    std::thread::sleep(std::time::Duration::from_millis(1500));
                    continue;
                }
            },
        };
        let line = j.to_string();
        if line != last {
            emit(line.clone());
            last = line;
        }
        if j["on"] != true {
            art_key.clear();
            art_try.clear();
            tries = 0;
        } else if let Some(p) = props {
            // обкладинку шлемо окремим рядком, коли змінився трек (YouTube віддає її із запізненням - до 8 спроб)
            let k = format!("{}|{}|{}", j["app"].as_str().unwrap_or(""), j["title"].as_str().unwrap_or(""), j["artist"].as_str().unwrap_or(""));
            if k != art_key {
                if k != art_try {
                    art_try = k.clone();
                    tries = 0;
                }
                if let Ok(th) = p.Thumbnail() {
                    if tries < 8 {
                        tries += 1;
                        let bytes = (|| -> windows::core::Result<Vec<u8>> {
                            let st = th.OpenReadAsync()?.get()?;
                            let n = st.Size()? as u32;
                            let rd = DataReader::CreateDataReader(&st)?;
                            rd.LoadAsync(n)?.get()?;
                            let mut buf = vec![0u8; n as usize];
                            rd.ReadBytes(&mut buf)?;
                            Ok(buf)
                        })()
                        .unwrap_or_default();
                        if !bytes.is_empty() {
                            emit(serde_json::json!({ "art": base64::engine::general_purpose::STANDARD.encode(&bytes), "key": k }).to_string());
                            art_key = k;
                        }
                    }
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(700));
    }
    Ok(())
}

fn decode_img(bytes: &[u8]) -> Option<sk::Pixmap> {
    if bytes.starts_with(&[0xFF, 0xD8]) {
        jpeg_to_pixmap(bytes)
    } else {
        sk::Pixmap::decode_png(bytes).ok()
    }
}

#[derive(Default, Clone)]
struct Smtc {
    on: bool,
    app: String,
    title: String,
    artist: String,
    playing: bool,
    next: bool,
    prev: bool,
    tpos: i64,
    tdur: i64,
}

pub struct Media {
    worker: Option<(Sender<String>, Arc<AtomicBool>, std::thread::JoinHandle<()>)>,
    start_at: DateTime<Local>,
    smtc: Option<Smtc>,
    smtc_art: Option<(String, sk::Pixmap)>,
    src: &'static str, // "", "aimp", "smtc"
    key: String,
    art: Option<sk::Pixmap>,
    cover_dir: Option<String>,
    // що показувати
    visible: bool,
    head: String,
    title: String,
    artist: String,
    app: String,
    pos: Option<f32>,
    dur_ms: i64,
    // згладжена позиція (мс) і момент її зняття; seek - ціль останньої перемотки (плеєр кілька секунд віддає застаріле)
    pms: i64,
    pms_at: Option<std::time::Instant>,
    seek: Option<(i64, std::time::Instant)>,
    playing: bool,
    prev_on: bool,
    next_on: bool,
    // оптимістичний стан після кліку: SMTC/AIMP оновлюються із запізненням, тому до підтвердження (або 2,5 с) показуємо бажаний
    want: Option<(bool, std::time::Instant)>,
    // під час зміни треку в браузері SMTC на мить віддає порожнє: картку ховаємо, лише якщо треку немає довше за кілька секунд (інакше віджет смикається)
    gone: Option<std::time::Instant>,
    // чи вкладка, що грає, - YouTube (кнопка «скачати» світиться лише тоді); перевірка раз на ~2 с
    yt: bool,
    yt_at: Option<std::time::Instant>,
    yt_dirty: bool,
    yt_busy: bool,
    // стабільний макет при зміні треку: слот обкладинки й висота верху тримаються, поки грає той самий плеєр (інакше картка стрибає й зсуває сусідні)
    hold_app: String,
    hold_art: bool,
    hold_h: f32,
    key_at: Option<std::time::Instant>,
}

impl Media {
    pub fn new() -> Media {
        Media {
            worker: None,
            start_at: Local::now(),
            smtc: None,
            smtc_art: None,
            src: "",
            key: String::new(),
            art: None,
            cover_dir: None,
            visible: false,
            head: "Зараз грає".into(),
            title: String::new(),
            artist: String::new(),
            app: String::new(),
            pos: None,
            dur_ms: 0,
            pms: 0,
            pms_at: None,
            seek: None,
            playing: false,
            prev_on: true,
            next_on: true,
            want: None,
            gone: None,
            yt: false,
            yt_at: None,
            yt_dirty: false,
            yt_busy: false,
            hold_app: String::new(),
            hold_art: false,
            hold_h: 0.0,
            key_at: None,
        }
    }
    /// фактичний стан відтворення з урахуванням щойно натиснутої кнопки
    fn eff(&mut self, actual: bool) -> bool {
        match self.want {
            Some((w, t)) if w != actual && std::time::Instant::now() < t => w,
            Some((w, t)) if w == actual || std::time::Instant::now() >= t => {
                let _ = (w, t);
                self.want = None;
                actual
            }
            _ => actual,
        }
    }
    fn stop_helper(&mut self) {
        if let Some((_, stop, _)) = self.worker.take() {
            stop.store(true, Ordering::Relaxed);
        }
    }
    fn start_helper(&mut self, env: &Env) {
        self.start_at = env.now + chrono::Duration::seconds(30);
        let (ctx, crx) = channel::<String>();
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, wake, st) = (env.tx.clone(), env.wake, stop.clone());
        let h = std::thread::spawn(move || {
            let emit = |line: String| {
                let _ = tx.send(Msg { key: "media|line".into(), res: Ok(line), bin: vec![] });
                crate::wake(wake);
            };
            if let Err(e) = smtc_loop(&st, &crx, &emit) {
                emit(serde_json::json!({ "error": e }).to_string());
            }
        });
        self.worker = Some((ctx, stop, h));
    }
    fn send(&mut self, c: &str, env: &Env) {
        if self.src == "aimp" {
            aimp_cmd(match c {
                "toggle" => 14,
                "next" => 17,
                _ => 18,
            });
            return;
        }
        match &self.worker {
            Some((tx, _, _)) => {
                let _ = tx.send(c.to_string());
            }
            None => env.log("media cmd: потік не запущено"),
        }
    }
    /// позиція, що не смикається: після перемотки тримаємо ціль, поки плеєр не наздожене; дрібні відкати назад ігноруємо
    fn smooth(&mut self, reported: i64) -> i64 {
        let now = std::time::Instant::now();
        let adv = |ms: i64, at: std::time::Instant, play: bool| if play { ms + at.elapsed().as_millis() as i64 } else { ms };
        let mut v = reported;
        if let Some((t, at)) = self.seek {
            let want = adv(t, at, self.playing);
            if at.elapsed().as_secs() < 5 && (reported - want).abs() > 3000 {
                v = want;
            } else {
                self.seek = None;
            }
        } else if let Some(at) = self.pms_at {
            let exp = adv(self.pms, at, self.playing);
            if self.playing && reported < exp && exp - reported < 3000 {
                v = exp;
            }
        }
        self.pms = v;
        self.pms_at = Some(now);
        v
    }
    fn set_cover_dir(&mut self, dir: &str) {
        if self.cover_dir.as_deref() == Some(dir) {
            return;
        }
        self.cover_dir = Some(dir.to_string());
        self.art = None;
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_lowercase();
            let stem_ok = ["cover", "folder", "front", "album"].iter().any(|s| n == format!("{s}.jpg") || n == format!("{s}.jpeg") || n == format!("{s}.png"));
            if stem_ok {
                if let Ok(b) = std::fs::read(e.path()) {
                    self.art = decode_img(&b);
                }
                break;
            }
        }
    }

    /// що показати: системна медіапанель, якщо там щось грає; інакше AIMP (грає або на паузі); інакше те, що на паузі в панелі
    fn show(&mut self) {
        let o = self.smtc.clone().unwrap_or_default();
        let smtc_on = o.on && !o.title.is_empty();
        let smtc_play = smtc_on && o.playing;
        let st = aimp_prop(0x40);
        if !smtc_play && st >= 1 {
            if let Some(ai) = aimp_info() {
                self.src = "aimp";
                let title = if !ai[5].is_empty() { ai[5].clone() } else { std::path::Path::new(&ai[3]).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default() };
                if self.hold_app != "aimp" {
                    self.hold_app = "aimp".into();
                    self.hold_art = false;
                    self.hold_h = 0.0;
                }
                let k = format!("aimp|{title}");
                if k != self.key {
                    self.key = k;
                    self.cover_dir = Some("?".into());
                    self.seek = None;
                    self.pms_at = None;
                }
                let dir = std::path::Path::new(&ai[3]).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
                self.set_cover_dir(&dir);
                self.title = title;
                self.artist = ai[1].clone();
                let dur: i64 = ai[6].parse().unwrap_or(0);
                let mut pos = aimp_prop(0x20) as i64;
                if dur > 0 && pos >= 0 {
                    pos = self.smooth(pos).clamp(0, dur);
                    self.dur_ms = dur;
                    self.pos = Some((pos as f32 / dur as f32).min(1.0));
                    self.app = format!("AIMP · {} / {}", hms(pos), hms(dur));
                } else {
                    self.pos = None;
                    self.app = "AIMP".into();
                }
                let pl = self.eff(st == 2);
                self.playing = pl;
                self.prev_on = true;
                self.next_on = true;
                self.head = if pl { "Зараз грає" } else { "На паузі" }.into();
                self.visible = true;
                self.gone = None;
                set_now("aimp", &self.title);
                return;
            }
        }
        if !smtc_on {
            if self.visible {
                let t = *self.gone.get_or_insert_with(std::time::Instant::now);
                if t.elapsed() < std::time::Duration::from_secs(6) {
                    return; // тримаємо попередній стан картки
                }
            }
            self.src = "";
            self.visible = false;
            self.gone = None;
            self.hold_app.clear();
            self.hold_art = false;
            self.hold_h = 0.0;
            return;
        }
        self.gone = None;
        self.src = "smtc";
        let k = format!("{}|{}|{}", o.app, o.title, o.artist);
        if o.app != self.hold_app {
            self.hold_app = o.app.clone();
            self.hold_art = false;
            self.hold_h = 0.0;
            self.art = None;
        }
        if k != self.key {
            self.key = k.clone();
            self.cover_dir = None;
            self.seek = None;
            self.pms_at = None;
            self.key_at = Some(std::time::Instant::now());
        }
        // нова обкладинка приходить із запізненням: до її появи (до 6 с) лишаємо попередню, щоб макет не стрибав
        self.art = match &self.smtc_art {
            Some((ak, p)) if *ak == k => Some(p.clone()),
            _ if self.art.is_some() && self.key_at.map_or(false, |t| t.elapsed().as_secs() < 6) => self.art.take(),
            _ => None,
        };
        self.title = o.title.clone();
        self.artist = o.artist.clone();
        if o.tdur > 0 && o.tpos >= 0 {
            self.dur_ms = o.tdur;
            let tp = self.smooth(o.tpos).clamp(0, o.tdur);
            self.pos = Some((tp as f32 / o.tdur as f32).min(1.0));
            self.app = format!("{} · {} / {}", app_label(&o.app), hms(tp), hms(o.tdur));
        } else {
            self.pos = None;
            self.app = app_label(&o.app);
        }
        let pl = self.eff(o.playing);
        self.playing = pl;
        // у браузерах прапорці SMTC ненадійні (на сторінці кнопки активні, а тут «недоступно») - там не тьмянимо
        let browser = is_browser_exe(&exe_of(&o.app));
        self.prev_on = o.prev || browser;
        self.next_on = o.next || browser;
        self.head = if pl { "Зараз грає" } else { "На паузі" }.into();
        self.visible = true;
        set_now(&o.app, &o.title);
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        self.stop_helper();
    }
}

impl Card for Media {
    fn key(&self) -> String {
        "media".into()
    }
    fn dirty(&mut self) -> bool {
        std::mem::take(&mut self.yt_dirty)
    }
    fn hold(&self) -> bool {
        DL_BUSY.load(Ordering::SeqCst)
    }
    fn title(&self) -> Option<String> {
        Some(self.head.clone())
    }
    fn visible(&self) -> bool {
        self.visible
    }
    fn sleep(&mut self) {
        self.stop_helper();
        self.start_at = Local::now();
        self.smtc = None;
        self.visible = false;
    }
    fn tick(&mut self, env: &mut Env) {
        if !env.cfg.show("media") {
            self.stop_helper();
            return;
        }
        let dead = match &self.worker {
            Some((_, _, h)) => h.is_finished(),
            None => true,
        };
        if dead {
            self.worker = None;
            if env.now >= self.start_at {
                self.start_helper(env);
            }
        }
        if self.visible && !self.yt_busy && have_ytdlp() && self.yt_at.map_or(true, |t| t.elapsed().as_secs() >= 3) {
            self.yt_at = Some(std::time::Instant::now());
            self.yt_busy = true;
            env.spawn("media|yt", || Ok(if yt_probe().is_some() { "1" } else { "0" }.to_string()));
        }
        self.show();
    }
    fn data(&mut self, sub: &str, res: Result<String, String>, env: &mut Env) {
        if sub == "yt" {
            self.yt_busy = false;
            let yt = matches!(res.as_deref(), Ok("1"));
            if yt != self.yt {
                self.yt = yt;
                self.yt_dirty = true;
            }
            return;
        }
        if sub == "dl" {
            match res {
                Ok(f) => env.toast.push(("Скачано".into(), f)),
                Err(e) => env.toast.push(("Не вдалось скачати".into(), e)),
            }
            return;
        }
        let Ok(ln) = res else { return };
        if ln.starts_with("{\"art\"") {
            if let Ok(j) = serde_json::from_str::<Value>(&ln) {
                if let (Some(a), Some(k)) = (j["art"].as_str(), j["key"].as_str()) {
                    if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(a) {
                        if let Some(p) = decode_img(&bytes) {
                            self.smtc_art = Some((k.to_string(), p));
                        }
                    }
                }
            }
        } else if let Ok(j) = serde_json::from_str::<Value>(&ln) {
            if let Some(m) = j["log"].as_str() {
                env.log(m);
                return;
            }
            if let Some(e) = j["error"].as_str() {
                env.log(&format!("media: {e}"));
            } else {
                self.smtc = Some(Smtc {
                    on: j["on"].as_bool().unwrap_or(false),
                    app: j["app"].as_str().unwrap_or("").into(),
                    title: j["title"].as_str().unwrap_or("").into(),
                    artist: j["artist"].as_str().unwrap_or("").into(),
                    playing: j["playing"].as_bool().unwrap_or(false),
                    next: j["next"].as_bool().unwrap_or(false),
                    prev: j["prev"].as_bool().unwrap_or(false),
                    tpos: j["tpos"].as_i64().unwrap_or(-1),
                    tdur: j["tdur"].as_i64().unwrap_or(-1),
                });
            }
        }
        self.show();
    }
    fn click(&mut self, id: i32, env: &mut Env) {
        if (100..200).contains(&id) {
            if self.pos.is_some() && self.dur_ms > 0 {
                let f = ((id - 100) as f32 + 0.5) / 100.0;
                let ms = (self.dur_ms as f32 * f) as i64;
                self.pos = Some(f);
                let now = std::time::Instant::now();
                self.seek = Some((ms, now));
                self.pms = ms;
                self.pms_at = Some(now);
                if self.src == "aimp" {
                    aimp_seek(ms);
                } else {
                    self.send(&format!("seek:{ms}"), env);
                }
            }
            return;
        }
        match id {
            1 => self.send("prev", env),
            2 => {
                self.send("toggle", env);
                let w = !self.playing;
                self.want = Some((w, std::time::Instant::now() + std::time::Duration::from_millis(2500)));
                self.playing = w;
                self.head = if w { "Зараз грає" } else { "На паузі" }.into();
            }
            3 => self.send("next", env),
            4 if !self.yt => env.toast.push(("Скачати".into(), "Скачування працює лише для YouTube у браузері".into())),
            4 => {
                let hwnd = HWND(env.wake as *mut _);
                let dir = default_dl_dir(env);
                match download_menu(hwnd, &dir) {
                    1 => start_download(env, false),
                    2 => start_download(env, true),
                    3 => {
                        if let Some(d) = pick_folder(hwnd, &dir) {
                            if let Some(o) = env.cfg.v.as_object_mut() {
                                o.insert("downloadDir".into(), Value::String(d));
                            }
                            crate::shell::save_cfg(env);
                            env.cfg_saved = true;
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    fn content(&mut self, cv: &mut Cv, w: f32, _env: &Env) -> f32 {
        let tt = T::new(11.0).semi().wrap();
        let ta = T::new(9.5).op(0.85).trim();
        let tp = T::new(9.0).op(0.55).trim();
        self.hold_art |= self.art.is_some();
        let art_w = if self.hold_art { 52.0 } else { 0.0 };
        let tw = w - art_w;
        let lh = 14.5f32;
        // назва: рівно 2 рядки максимум (BlockLineHeight 14,5), хвіст - трикрапка
        let mut title = self.title.clone();
        let nat = cv.line_h(&tt);
        let mut lines = ((cv.measure(&tt, &title, tw).1 / nat).round() as i32).max(1);
        if lines > 2 {
            while !title.is_empty() && ((cv.measure(&tt, &format!("{title}…"), tw).1 / nat).round() as i32) > 2 {
                let cut = title.char_indices().last().map(|x| x.0).unwrap_or(0);
                title.truncate(cut);
            }
            title = format!("{}…", title.trim_end());
            lines = 2;
        }
        let th = lines as f32 * lh;
        let ah = if self.artist.is_empty() { 0.0 } else { cv.line_h(&ta) };
        let ph = cv.line_h(&tp);
        let txt_h = th + ah + ph;
        let top_h = txt_h.max(if self.hold_art { 44.0 } else { 0.0 }).max(self.hold_h);
        self.hold_h = top_h;
        let pos_h = if self.pos.is_some() { 6.0 + 3.0 } else { 0.0 };
        let icon_s = T::new(14.0).mdl();
        let icon_p = T::new(16.0).mdl();
        let bh = cv.line_h(&icon_p) + 6.0;
        let total = top_h + pos_h + 4.0 + bh;
        if cv.dry {
            return total;
        }
        if let Some(a) = &self.art {
            cv.image(a, 0.0, 0.0, 44.0, 44.0, 5.0);
        } else if self.hold_art {
            cv.rect(0.0, 0.0, 44.0, 44.0, 5.0, hex("#14FFFFFF")); // місце під обкладинку, поки вантажиться
        }
        let ty = (top_h - txt_h) / 2.0;
        cv.text(&tt, &title, art_w, ty, tw);
        if ah > 0.0 {
            cv.text(&ta, &self.artist, art_w, ty + th, tw);
        }
        cv.text(&tp, &self.app, art_w, ty + th + ah, tw);
        if let Some(f) = self.pos {
            let y = top_h + 6.0;
            cv.rect(0.0, y, w, 3.0, 1.5, hex("#33FFFFFF"));
            cv.rect(0.0, y, (w * f).max(1.0), 3.0, 1.5, hex("#3FA7FF"));
            // клік по смузі = перемотування: 100 вузьких зон, id 100..199
            let seg = w / 100.0;
            for i in 0..100 {
                cv.hit(i as f32 * seg, y - 5.0, seg + 0.5, 13.0, 100 + i);
            }
        }
        let yb = top_h + pos_h + 4.0;
        let play = if self.playing { "\u{E769}" } else { "\u{E768}" };
        let mut btns: Vec<(&str, &T, i32, bool)> = vec![("\u{E892}", &icon_s, 1, self.prev_on), (play, &icon_p, 2, true), ("\u{E893}", &icon_s, 3, self.next_on), ("\u{E896}", &icon_s, 4, self.yt)];
        if !have_ytdlp() {
            btns.pop();
        }
        let bw: Vec<f32> = btns.iter().map(|(g, t, _, _)| cv.width(t, g) + 14.0).collect();
        let mut x = (w - bw.iter().sum::<f32>()) / 2.0;
        for (i, (g, t, id, on)) in btns.iter().enumerate() {
            let hov = cv.hov(*id);
            if hov {
                cv.rect(x, yb, bw[i], bh, 0.0, hex("#22FFFFFF"));
            }
            let mut tt2 = (*t).clone().c(if hov { "#FFFFFF" } else { "#D5DEE7" });
            if !on {
                tt2 = tt2.op(0.4);
            }
            cv.text(&tt2, g, x + 7.0, yb + (bh - cv.line_h(&tt2)) / 2.0, bw[i]);
            cv.hit(x, yb, bw[i], bh, *id);
            x += bw[i];
        }
        let _ = PCWSTR::null();
        total
    }
}
