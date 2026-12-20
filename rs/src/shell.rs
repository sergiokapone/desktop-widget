// Оболонка: значок у треї й сповіщення, контекстне меню, збереження конфігу, автозапуск, положення відносно інших вікон.
use crate::card::*;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Graphics::Gdi::*;
use std::cell::RefCell;
use std::collections::HashMap;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_TRAY: u32 = WM_APP + 1;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn copy_w(dst: &mut [u16], s: &str) {
    let w: Vec<u16> = s.encode_utf16().collect();
    let n = w.len().min(dst.len() - 1);
    dst[..n].copy_from_slice(&w[..n]);
    dst[n] = 0;
}

fn nid(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() }
}

pub fn tray_add(hwnd: HWND, root: &std::path::Path) {
    unsafe {
        let ico = root.join("icon.ico");
        let w = wide(&ico.to_string_lossy());
        let h = LoadImageW(None, PCWSTR(w.as_ptr()), IMAGE_ICON, 16, 16, LR_LOADFROMFILE).ok().map(|h| HICON(h.0)).or_else(|| LoadIconW(None, IDI_APPLICATION).ok()).unwrap_or_default();
        let mut d = nid(hwnd);
        d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        d.uCallbackMessage = WM_TRAY;
        d.hIcon = h;
        copy_w(&mut d.szTip, "Desktop Widget: клік - показати/сховати, ПКМ - меню");
        let _ = Shell_NotifyIconW(NIM_ADD, &d);
    }
}

pub fn tray_remove(hwnd: HWND) {
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid(hwnd));
    }
}

pub fn balloon(hwnd: HWND, title: &str, text: &str) {
    unsafe {
        let mut d = nid(hwnd);
        d.uFlags = NIF_INFO;
        d.dwInfoFlags = NIIF_INFO;
        copy_w(&mut d.szInfoTitle, title);
        copy_w(&mut d.szInfo, text);
        let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
    }
}

/// Записує config.json у тому ж форматі (порядок ключів зберігається)
pub fn save_cfg(env: &Env) {
    if let Ok(s) = serde_json::to_string_pretty(&env.cfg.v) {
        let _ = std::fs::write(&env.cfg.path, s);
    }
}

pub fn cfg_stamp(env: &Env) -> Option<std::time::SystemTime> {
    std::fs::metadata(&env.cfg.path).and_then(|m| m.modified()).ok()
}

pub fn restart() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).args(std::env::args_os().skip(1)).spawn();
    }
}

fn startup_lnk() -> PathBuf {
    PathBuf::from(std::env::var("APPDATA").unwrap_or_default()).join("Microsoft\\Windows\\Start Menu\\Programs\\Startup\\Desktop Widget (Rust).lnk")
}

pub fn autostart_on() -> bool {
    startup_lnk().exists()
}

/// Ярлик у папці Startup (як install-autostart.ps1 у PowerShell-версії)
pub fn set_autostart(on: bool) {
    let lnk = startup_lnk();
    if !on {
        let _ = std::fs::remove_file(&lnk);
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let dir = exe.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    let cmd = format!(
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{}'); $s.TargetPath='{}'; $s.WorkingDirectory='{}'; $s.Description='Desktop widget (Rust)'; $s.Save()",
        lnk.display(),
        exe.display(),
        dir
    );
    let _ = std::process::Command::new("powershell.exe").args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &cmd]).creation_flags(0x0800_0000).status();
}

pub fn open_path(p: &std::path::Path) {
    unsafe {
        let w = wide(&p.to_string_lossy());
        ShellExecuteW(None, windows::core::w!("open"), PCWSTR(w.as_ptr()), None, None, SW_SHOWNORMAL);
    }
}

/// Відкриває URL, програму або токен (taskmgr, explorer); без очікування
pub fn open_target(t: &str) {
    let t = t.to_string();
    std::thread::spawn(move || unsafe {
        let (file, args) = match t.as_str() {
            "mediaapp" => {
                crate::cards::media::focus_player();
                return;
            }
            "taskmgr" => ("taskmgr.exe".to_string(), None),
            "explorer" => ("explorer.exe".to_string(), Some("shell:MyComputerFolder")),
            _ => (t.clone(), None),
        };
        let f = wide(&file);
        let a = args.map(wide);
        ShellExecuteW(None, windows::core::w!("open"), PCWSTR(f.as_ptr()), a.as_ref().map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr())), None, SW_SHOWNORMAL);
    });
}

pub fn class_of(h: HWND) -> String {
    let mut b = [0u16; 64];
    let n = unsafe { GetClassNameW(h, &mut b) } as usize;
    String::from_utf16_lossy(&b[..n])
}

/// Win+D: активне вікно - сам робочий стіл
pub fn desktop_shown() -> bool {
    let c = class_of(unsafe { GetForegroundWindow() });
    c == "WorkerW" || c == "Progman"
}

/// чи є під вікном видиме чуже вікно (тоді його треба опустити на дно)
pub fn has_visible_below(h: HWND) -> bool {
    unsafe {
        let mut me = 0u32;
        GetWindowThreadProcessId(h, Some(&mut me));
        let mut n = GetWindow(h, GW_HWNDNEXT).ok();
        while let Some(w) = n {
            if IsWindowVisible(w).as_bool() {
                let mut p = 0u32;
                GetWindowThreadProcessId(w, Some(&mut p));
                if p != me {
                    let c = class_of(w);
                    if c != "WorkerW" && c != "Progman" {
                        return true;
                    }
                }
            }
            n = GetWindow(w, GW_HWNDNEXT).ok();
        }
        false
    }
}

pub fn find_workerw() -> Option<HWND> {
    unsafe {
        let prog = FindWindowW(windows::core::w!("Progman"), PCWSTR::null()).ok()?;
        let mut r = 0usize;
        SendMessageTimeoutW(prog, 0x052C, WPARAM(0), LPARAM(0), SMTO_NORMAL, 1000, Some(&mut r));
        let mut worker: Option<HWND> = None;
        let mut top = FindWindowExW(None, None, windows::core::w!("WorkerW"), PCWSTR::null()).ok();
        while let Some(h) = top {
            if FindWindowExW(Some(h), None, windows::core::w!("SHELLDLL_DefView"), PCWSTR::null()).is_ok() {
                worker = FindWindowExW(None, Some(h), windows::core::w!("WorkerW"), PCWSTR::null()).ok();
                break;
            }
            top = FindWindowExW(None, Some(h), windows::core::w!("WorkerW"), PCWSTR::null()).ok();
        }
        worker
    }
}

pub fn card_name(k: &str) -> String {
    let base = k.trim_end_matches(|c: char| c.is_ascii_digit());
    match base {
        "clock" => "Годинник",
        "weather" => "Погода",
        "calendar" => "Календар",
        "date" => "Дата й події",
        "battery" => "Батарея",
        "gauges" => "ЦП і ОЗУ",
        "drives" => "Диски",
        "light" => "Світло",
        "alert" => "Тривога",
        "air" => "Повітря й УФ",
        "rates" => "Курс НБУ",
        "lostfilm" => "LostFilm",
        "arxiv" => "arXiv",
        "net" => "Мережа",
        "moon" => "Місяць і день",
        "space" => "Сонце й космічна погода",
        "procs" => "Найважчі процеси",
        "hist" => "Наука цього дня",
        "media" => "Зараз грає",
        "tv" => "Телевізор",
        "timer" => "Таймер",
        "phone" => return if k == "phone" { "Телефон".to_string() } else { format!("Телефон {}", &k[5..]) },
        _ => return k.to_string(),
    }
    .to_string()
}

/// запасний значок секундоміра (у папці icons немає ⏱), 64x64, зменшується так само, як PNG
fn stopwatch_icon() -> Option<tiny_skia::Pixmap> {
    use tiny_skia::*;
    let mut pm = Pixmap::new(64, 64)?;
    let mut p = Paint::default();
    p.anti_alias = true;
    let mut fill = |pm: &mut Pixmap, path: &Path, c: (u8, u8, u8)| {
        p.set_color_rgba8(c.0, c.1, c.2, 255);
        pm.fill_path(path, &p, FillRule::Winding, Transform::identity(), None);
    };
    let circle = |cx: f32, cy: f32, r: f32| PathBuilder::from_circle(cx, cy, r);
    fill(&mut pm, &circle(32.0, 37.0, 24.0)?, (0x55, 0x6B, 0x82));
    fill(&mut pm, &circle(32.0, 37.0, 20.0)?, (0xF2, 0xF6, 0xFA));
    let btn = PathBuilder::from_rect(Rect::from_xywh(26.0, 4.0, 12.0, 7.0)?);
    fill(&mut pm, &btn, (0x55, 0x6B, 0x82));
    let stem = PathBuilder::from_rect(Rect::from_xywh(29.0, 9.0, 6.0, 6.0)?);
    fill(&mut pm, &stem, (0x55, 0x6B, 0x82));
    let hand = PathBuilder::from_rect(Rect::from_xywh(30.0, 22.0, 4.0, 17.0)?);
    fill(&mut pm, &hand, (0xE5, 0x40, 0x2D));
    fill(&mut pm, &circle(32.0, 38.0, 4.0)?, (0xE5, 0x40, 0x2D));
    Some(pm)
}

thread_local! {
    static ICONS: RefCell<HashMap<String, Option<HBITMAP>>> = RefCell::new(HashMap::new());
}

fn emoji_of(k: &str) -> Option<&'static str> {
    Some(match k.trim_end_matches(|c: char| c.is_ascii_digit()) {
        "clock" => "1f552",
        "light" => "1f4a1",
        "weather" => "26c5",
        "calendar" => "1f4c5",
        "date" => "1f4dc",
        "battery" => "1f50b",
        "gauges" => "1f4ca",
        "drives" => "1f4be",
        "alert" => "1f6a8",
        "air" => "1f343",
        "rates" => "1f4b0",
        "lostfilm" => "1f4fa",
        "arxiv" => "1f4dc",
        "net" => "1f310",
        "moon" => "1f319",
        "phone" => "1f4f1",
        "space" => "2600",
        "procs" => "2699",
        "hist" => "1f52c",
        "media" => "1f3b5",
        "tv" => "1f4fa",
        "timer" => "23f1",
        _ => return None,
    })
}

/// значки меню вшито в exe (папка icons більше не потрібна; файл у icons поруч з exe має пріоритет)
fn embedded_icon(code: &str) -> Option<&'static [u8]> {
    Some(match code {
        "1f310" => include_bytes!("../../icons/1f310.png"),
        "1f319" => include_bytes!("../../icons/1f319.png"),
        "1f343" => include_bytes!("../../icons/1f343.png"),
        "1f3b5" => include_bytes!("../../icons/1f3b5.png"),
        "1f4a1" => include_bytes!("../../icons/1f4a1.png"),
        "1f4b0" => include_bytes!("../../icons/1f4b0.png"),
        "1f4be" => include_bytes!("../../icons/1f4be.png"),
        "1f4c5" => include_bytes!("../../icons/1f4c5.png"),
        "1f4ca" => include_bytes!("../../icons/1f4ca.png"),
        "1f4dc" => include_bytes!("../../icons/1f4dc.png"),
        "1f4f1" => include_bytes!("../../icons/1f4f1.png"),
        "1f4fa" => include_bytes!("../../icons/1f4fa.png"),
        "1f50b" => include_bytes!("../../icons/1f50b.png"),
        "1f52c" => include_bytes!("../../icons/1f52c.png"),
        "1f552" => include_bytes!("../../icons/1f552.png"),
        "1f6a8" => include_bytes!("../../icons/1f6a8.png"),
        "2600" => include_bytes!("../../icons/2600.png"),
        "2699" => include_bytes!("../../icons/2699.png"),
        "26c5" => include_bytes!("../../icons/26c5.png"),
        _ => return None,
    })
}

/// 16x16 значок для меню з PNG (Twemoji) у папці icons: усереднення при зменшенні, DIB з попередньо множеним альфа
fn menu_bitmap(dir: &std::path::Path, key: &str) -> Option<HBITMAP> {
    let code = emoji_of(key)?;
    ICONS.with(|c| {
        if let Some(b) = c.borrow().get(code) {
            return *b;
        }
        let r = (|| unsafe {
            let pm = match std::fs::read(dir.join(format!("{code}.png"))).ok().or_else(|| embedded_icon(code).map(|b| b.to_vec())).and_then(|png| tiny_skia::Pixmap::decode_png(&png).ok()) {
                Some(p) => p,
                None => stopwatch_icon()?,
            };
            let (sw, sh) = (pm.width() as usize, pm.height() as usize);
            let src = pm.data();
            let mut bi = BITMAPINFO::default();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = 16;
            bi.bmiHeader.biHeight = -16;
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            bi.bmiHeader.biCompression = BI_RGB.0;
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let hb = CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let dst = std::slice::from_raw_parts_mut(bits as *mut u8, 16 * 16 * 4);
            for y in 0..16usize {
                for x in 0..16usize {
                    let (x0, x1) = (x * sw / 16, ((x + 1) * sw / 16).max(x * sw / 16 + 1));
                    let (y0, y1) = (y * sh / 16, ((y + 1) * sh / 16).max(y * sh / 16 + 1));
                    let mut acc = [0f32; 4];
                    let mut n = 0f32;
                    for yy in y0..y1.min(sh) {
                        for xx in x0..x1.min(sw) {
                            let i = (yy * sw + xx) * 4;
                            for k in 0..4 {
                                acc[k] += src[i + k] as f32;
                            }
                            n += 1.0;
                        }
                    }
                    let o = (y * 16 + x) * 4;
                    // tiny-skia: RGBA (премультиплікований) -> BGRA
                    dst[o] = (acc[2] / n) as u8;
                    dst[o + 1] = (acc[1] / n) as u8;
                    dst[o + 2] = (acc[0] / n) as u8;
                    dst[o + 3] = (acc[3] / n) as u8;
                }
            }
            Some(hb)
        })();
        c.borrow_mut().insert(code.to_string(), r);
        r
    })
}

pub struct MenuState {
    pub icons: PathBuf,
    pub edit: bool,
    pub horiz: bool,
    pub theme: String,
    pub hover_bar: bool,
    pub card_actions: bool,
    pub only_shows: bool,           // повторне меню лише зі списком віджетів (щоб відмітити кілька підряд)
    pub pos: Option<(i32, i32)>,
    pub mons: Vec<(String, bool)>, // підписи моніторів (основний першим) і чи вибраний
    pub locked: bool,
    pub mirror: bool,
    pub keys: Vec<(usize, String, String, bool, u8)>, // індекс картки, ключ, назва, показується, номер колонки
    pub drives_show: String,
    pub led_mode: String,
    pub update: Option<String>, // версія, яка чекає встановлення
}

pub const ID_EDIT: usize = 1;
pub const ID_LOCK: usize = 2;
pub const ID_MIRROR: usize = 3;
pub const ID_AUTOSTART: usize = 4;
pub const ID_OPENCFG: usize = 5;
pub const ID_RESTART: usize = 6;
pub const ID_EXIT: usize = 7;
pub const ID_SHOW: usize = 100; // + індекс
pub const ID_LIST: usize = 200; // 200 all, 201 removable
pub const ID_THEME: usize = 500; // 500 авто, 501 темна, 502 світла
pub const ID_REFRESH: usize = 8;
pub const ID_UPDATE: usize = 10;
pub const ID_UPDATE_NOW: usize = 12;
pub const ID_UPDATE_SKIP: usize = 13;
pub const ID_HOVERBAR: usize = 9;
pub const ID_ACTIONS: usize = 11;
pub const ID_MON: usize = 400; // 400 дублювати, 401.. монітори
pub const ID_MODE: usize = 300; // 300 вертикальний, 301 горизонтальний
pub const ID_LED: usize = 210; // 210 all, 211 removable, 212 off

/// Показує меню біля курсора; повертає вибраний пункт (0 - нічого)
pub fn popup_menu(hwnd: HWND, st: &MenuState) -> (usize, (i32, i32)) {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return (0, (0, 0)) };
        let add = |menu: HMENU, id: usize, text: &str, checked: bool| {
            let mut w = wide(text);
            let _ = AppendMenuW(menu, MF_STRING | if checked { MF_CHECKED } else { MF_UNCHECKED }, id, PCWSTR(w.as_ptr()));
            let _ = &mut w;
        };
        let add_ico = |menu: HMENU, id: usize, text: &str, checked: bool, key: &str| {
            let mut w = wide(text);
            let mut mii = MENUITEMINFOW { cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32, fMask: MIIM_ID | MIIM_STRING | MIIM_STATE | MIIM_BITMAP, fState: if checked { MFS_CHECKED } else { MFS_UNCHECKED }, wID: id as u32, dwTypeData: PWSTR(w.as_mut_ptr()), ..Default::default() };
            if let Some(b) = menu_bitmap(&st.icons, key) {
                mii.hbmpItem = b;
            }
            let pos = GetMenuItemCount(Some(menu)).max(0) as u32;
            let _ = InsertMenuItemW(menu, pos, true, &mii);
        };
        let sep = |menu: HMENU| {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        };
        let sub = |menu: HMENU, sm: HMENU, text: &str| {
            let w = wide(text);
            let _ = AppendMenuW(menu, MF_POPUP, sm.0 as usize, PCWSTR(w.as_ptr()));
        };
        if let Some(v) = &st.update {
            add(m, ID_UPDATE_NOW, &format!("\u{2B06}  Є оновлення {v} — встановити"), false);
            add(m, ID_UPDATE_SKIP, &format!("Пропустити версію {v}"), false);
            sep(m);
        }
        add(m, ID_REFRESH, "\u{27F3}  Оновити все", false);
        sep(m);
        // Віджети
        let shows = CreatePopupMenu().unwrap();
        let mut prev_col: Option<u8> = None;
        for (idx, k, label, on, col) in st.keys.iter() {
            if prev_col.map_or(false, |p| p != *col) {
                sep(shows);
            }
            prev_col = Some(*col);
            add_ico(shows, ID_SHOW + idx, label, *on, k);
        }
        if st.only_shows {
            let (pt, r) = track(hwnd, shows, st.pos);
            let _ = DestroyMenu(shows);
            let _ = DestroyMenu(m);
            return (r, pt);
        }
        sub(m, shows, "Віджети");
        let mm = CreatePopupMenu().unwrap();
        add(mm, ID_MODE, "Вертикальний", !st.horiz);
        add(mm, ID_MODE + 1, "Горизонтальний", st.horiz);
        sub(m, mm, "Режим");
        add(m, ID_EDIT, "Перетягувати картки", st.edit);
        let th = CreatePopupMenu().unwrap();
        add(th, ID_THEME, "Авто (як у Windows)", st.theme != "dark" && st.theme != "light");
        add(th, ID_THEME + 1, "Темна", st.theme == "dark");
        add(th, ID_THEME + 2, "Світла", st.theme == "light");
        sub(m, th, "Тема");
        add(m, ID_HOVERBAR, "Панель кнопок при наведенні", st.hover_bar);
        add(m, ID_ACTIONS, "Значки дій на картках", st.card_actions);
        if st.mons.len() > 1 {
            let mo = CreatePopupMenu().unwrap();
            add(mo, ID_MON, "Дублювати", st.mirror);
            for (i, (name, on)) in st.mons.iter().enumerate() {
                add(mo, ID_MON + 1 + i, name, *on && !st.mirror);
            }
            sub(m, mo, "Монітор");
        } else {
            add(m, ID_MIRROR, "Дублювати на всіх моніторах", st.mirror);
        }
        // Диски
        let dm = CreatePopupMenu().unwrap();
        let lm = CreatePopupMenu().unwrap();
        add(lm, ID_LIST, "Усі диски", st.drives_show != "removable");
        add(lm, ID_LIST + 1, "Лише змінні (USB, SD)", st.drives_show == "removable");
        sub(dm, lm, "Які показувати");
        let om = CreatePopupMenu().unwrap();
        add(om, ID_LED, "На всіх дисках", st.led_mode == "all");
        add(om, ID_LED + 1, "Лише на змінних", st.led_mode == "removable");
        add(om, ID_LED + 2, "Вимкнено", st.led_mode == "off");
        sub(dm, om, "Світлодіоди активності");
        sub(m, dm, "Диски");
        add(m, ID_LOCK, "Заблокувати позицію", st.locked);
        add(m, ID_AUTOSTART, "Автозапуск з Windows", autostart_on());
        sep(m);
        add(m, ID_OPENCFG, "Відкрити config.json", false);
        add(m, ID_RESTART, "Перезапустити", false);
        add(m, ID_UPDATE, &format!("Перевірити оновлення (v{})", crate::update::VERSION), false);
        sep(m);
        add(m, ID_EXIT, "Вийти", false);
        let (pt, r) = track(hwnd, m, st.pos);
        let _ = DestroyMenu(m);
        (r, pt)
    }
}

/// Показує меню в точці (за замовчуванням біля курсора); повертає (лівий верх останнього відкритого вікна меню, пункт)
unsafe fn track(hwnd: HWND, m: HMENU, pos: Option<(i32, i32)>) -> ((i32, i32), usize) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    if let Some((x, y)) = pos {
        pt = POINT { x, y };
    }
    // поки меню відкрите, стежимо за його вікнами (#32768): після кліку треба знати, де стояло підменю
    let stop = Arc::new(AtomicBool::new(false));
    let st2 = stop.clone();
    let th = std::thread::spawn(move || {
        let mut seen: Vec<(isize, (i32, i32))> = Vec::new();
        while !st2.load(Ordering::Relaxed) {
            unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> windows::core::BOOL {
                let v = &mut *(lp.0 as *mut Vec<(isize, RECT)>);
                let mut cls = [0u16; 16];
                let n = GetClassNameW(h, &mut cls) as usize;
                if String::from_utf16_lossy(&cls[..n]) == "#32768" && IsWindowVisible(h).as_bool() {
                    let mut r = RECT::default();
                    if GetWindowRect(h, &mut r).is_ok() {
                        v.push((h.0 as isize, r));
                    }
                }
                windows::core::BOOL(1)
            }
            let mut v: Vec<(isize, RECT)> = Vec::new();
            let _ = EnumWindows(Some(cb), LPARAM(&mut v as *mut _ as isize));
            for (h, r) in v {
                if let Some(e) = seen.iter_mut().find(|e| e.0 == h) {
                    e.1 = (r.left, r.top);
                } else {
                    seen.push((h, (r.left, r.top)));
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        seen.last().map(|e| e.1)
    });
    let _ = SetForegroundWindow(hwnd);
    let r = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, Some(0), hwnd, None);
    stop.store(true, Ordering::Relaxed);
    let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
    let last = th.join().ok().flatten().unwrap_or((pt.x, pt.y));
    (last, r.0 as usize)
}


/// Світла тема програм Windows (лише читання з реєстру; нічого не пишемо)
pub fn system_light() -> bool {
    use windows::Win32::System::Registry::*;
    unsafe {
        let mut v = 0u32;
        let mut n = 4u32;
        let r = RegGetValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"), w!("AppsUseLightTheme"), RRF_RT_REG_DWORD, None, Some(&mut v as *mut u32 as *mut core::ffi::c_void), Some(&mut n));
        r.is_ok() && v != 0
    }
}

/// Найвищий видимий контекстний/системний пункт меню (#32768), якщо є: віджет не має перекривати меню робочого столу
pub fn top_menu() -> Option<HWND> {
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> windows::core::BOOL {
        let mut cls = [0u16; 16];
        let n = GetClassNameW(h, &mut cls) as usize;
        if String::from_utf16_lossy(&cls[..n]) == "#32768" && IsWindowVisible(h).as_bool() {
            *(lp.0 as *mut Option<HWND>) = Some(h);
            return windows::core::BOOL(0);
        }
        windows::core::BOOL(1)
    }
    let mut found: Option<HWND> = None;
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut found as *mut _ as isize));
    }
    found
}
