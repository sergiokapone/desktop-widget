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

/// Explorer перезапустився й забув усі значки трею: додати наш знову на найближчому такті
pub static TRAY_LOST: AtomicBool = AtomicBool::new(false);

/// Повідомлення «TaskbarCreated», яке Explorer розсилає після свого запуску
pub fn taskbar_msg() -> u32 {
    static M: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *M.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

pub fn tray_add(hwnd: HWND, root: &std::path::Path) {
    unsafe {
        // значок вшито в exe (ресурс 1); файл icon.ico поруч - лише запасний шлях
        let embedded = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)
            .ok()
            .and_then(|hi| LoadImageW(Some(hi.into()), PCWSTR(1usize as *const u16), IMAGE_ICON, 16, 16, LR_DEFAULTCOLOR).ok())
            .map(|h| HICON(h.0));
        let h = embedded
            .or_else(|| {
                let w = wide(&root.join("icon.ico").to_string_lossy());
                LoadImageW(None, PCWSTR(w.as_ptr()), IMAGE_ICON, 16, 16, LR_LOADFROMFILE).ok().map(|h| HICON(h.0))
            })
            .or_else(|| LoadIconW(None, IDI_APPLICATION).ok())
            .unwrap_or_default();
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
    if let Err(e) = env.cfg.save() {
        env.log(&format!("config: {e}"));
    }
}

/// Типова гаряча клавіша «підняти / сховати віджет» (config: hotkey; "" - вимкнено)
pub const HOTKEY_DEFAULT: &str = "Ctrl+Alt+W";

/// "Ctrl+Alt+W" -> (модифікатори RegisterHotKey, код клавіші). Потрібен хоча б один модифікатор, крім F1-F24
pub fn parse_hotkey(s: &str) -> Option<(u32, u32)> {
    let (mut mods, mut key) = (0u32, None);
    for p in s.split('+').map(|p| p.trim().to_uppercase()) {
        let m = match p.as_str() {
            "ALT" => 1,
            "CTRL" | "CONTROL" => 2,
            "SHIFT" => 4,
            "WIN" => 8,
            _ => 0,
        };
        if m != 0 {
            mods |= m;
            continue;
        }
        let vk = match p.as_bytes() {
            [c] if c.is_ascii_alphanumeric() => *c as u32,
            [b'F', rest @ ..] => std::str::from_utf8(rest).ok()?.parse::<u32>().ok().filter(|n| (1..=24).contains(n)).map(|n| 0x6F + n)?,
            _ => match p.as_str() {
                "SPACE" => 0x20,
                "HOME" => 0x24,
                "END" => 0x23,
                "INSERT" => 0x2D,
                "PAUSE" => 0x13,
                _ => return None,
            },
        };
        if key.replace(vk).is_some() {
            return None;
        }
    }
    let key = key?;
    (mods != 0 || (0x70..=0x87).contains(&key)).then_some((mods, key))
}

pub fn cfg_stamp(env: &Env) -> Option<std::time::SystemTime> {
    std::fs::metadata(&env.cfg.path).and_then(|m| m.modified()).ok()
}

pub fn restart() -> bool {
    std::env::current_exe().and_then(|exe| std::process::Command::new(exe).args(std::env::args_os().skip(1)).spawn()).is_ok()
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

/// Кладе текст у буфер обміну; false, якщо буфер зайнятий іншою програмою
pub fn copy_text(s: &str) -> bool {
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    use windows::Win32::System::Ole::CF_UNICODETEXT;
    let w = wide(s);
    unsafe {
        // буфер на мить може тримати інша програма (менеджер буфера): кілька коротких спроб
        if !(0..5).any(|i| {
            if i > 0 {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            OpenClipboard(None).is_ok()
        }) {
            return false;
        }
        let ok = (|| -> windows::core::Result<()> {
            let h = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2)?;
            let p = GlobalLock(h) as *mut u16;
            if p.is_null() {
                let _ = GlobalFree(Some(h));
                return Err(windows::core::Error::from_win32());
            }
            std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
            let _ = GlobalUnlock(h);
            // після вдалого SetClipboardData пам'яттю володіє система
            if let Err(e) = EmptyClipboard().and_then(|_| SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(h.0))).map(|_| ())) {
                let _ = GlobalFree(Some(h));
                return Err(e);
            }
            Ok(())
        })()
        .is_ok();
        let _ = CloseClipboard();
        ok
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
        "github" => "GitHub",
        "net" => "Мережа",
        "moon" => "Місяць і день",
        "space" => "Сонце й космічна погода",
        "procs" => "Найважчі процеси",
        "hist" => "Наука цього дня",
        "media" => "Зараз грає",
        "tv" => "Телевізор",
        "timer" => "Таймер",
        "rec" => "Запис екрана",
        "windows" => "Вікна",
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

fn rec_icon() -> Option<tiny_skia::Pixmap> {
    use tiny_skia::*;
    let mut pm = Pixmap::new(64, 64)?;
    let mut p = Paint::default();
    p.anti_alias = true;
    p.set_color_rgba8(0x55, 0x6B, 0x82, 255);
    pm.fill_path(&PathBuilder::from_circle(32.0, 32.0, 28.0)?, &p, FillRule::Winding, Transform::identity(), None);
    p.set_color_rgba8(0xE5, 0x40, 0x2D, 255);
    pm.fill_path(&PathBuilder::from_circle(32.0, 32.0, 19.0)?, &p, FillRule::Winding, Transform::identity(), None);
    Some(pm)
}

fn win_icon() -> Option<tiny_skia::Pixmap> {
    use tiny_skia::*;
    let mut pm = Pixmap::new(64, 64)?;
    let mut p = Paint::default();
    for (x, y, w, h, c) in [(4.0, 8.0, 56.0, 48.0, (0x55, 0x6B, 0x82)), (8.0, 20.0, 48.0, 32.0, (0xF2, 0xF6, 0xFA)), (8.0, 12.0, 48.0, 8.0, (0x2B, 0x7F, 0xD8))] {
        p.set_color_rgba8(c.0, c.1, c.2, 255);
        pm.fill_rect(Rect::from_xywh(x, y, w, h)?, &p, Transform::identity(), None);
    }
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
        "github" => "1f419",
        "net" => "1f310",
        "moon" => "1f319",
        "phone" => "1f4f1",
        "space" => "2600",
        "procs" => "2699",
        "hist" => "1f52c",
        "media" => "1f3b5",
        "tv" => "1f4fa",
        "timer" => "23f1",
        "rec" => "rec",
        "windows" => "win",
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
        "1f419" => include_bytes!("../../icons/1f419.png"),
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
                None if code == "rec" => rec_icon()?,
                None if code == "win" => win_icon()?,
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
    pub glass: i64, // glassAlpha
    pub hover_bar: bool,
    pub card_actions: bool,
    pub no_mouse: bool, // кліки проходять крізь віджет
    pub details: bool, // панель подробиць при наведенні
    pub help: bool,    // значок «?» з довідкою
    pub only_shows: bool,           // повторне меню лише зі списком віджетів (щоб відмітити кілька підряд)
    pub pos: Option<(i32, i32)>,
    pub mons: Vec<(String, bool)>, // підписи моніторів (основний першим) і чи вибраний
    pub locked: bool,
    pub mirror: bool,
    pub keys: Vec<(usize, String, String, bool, u8)>, // індекс картки, ключ, назва, показується, номер колонки
    pub drives_show: String,
    pub led_mode: String,
    pub light_sound: String, // lightSound: off | beep | voice | файл .wav
    pub win_preview: bool,   // windowsView: icons | preview
    pub rec_button: usize,   // recButton: 0 open | 1 copy | 2 both
    pub auto_update: bool,
    pub layouts: Vec<(String, bool)>, // збережені розташування і чи воно зараз діє
    pub update: Option<String>, // версія, яка чекає встановлення
    pub far_empty: bool,        // крайня ліва колонка порожня: у списку з'являється місце для скидання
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
pub const ID_MOVE: usize = 600; // пункт списку віджетів перетягнули в іншу колонку (дані в MOVE_*)
pub const ID_NEWCOL: usize = 601;
pub const ID_HDR: usize = 700; // заголовки колонок у списку (неактивні), 700..709
pub const ID_THEME: usize = 500; // + індекс у gfx::THEMES
pub const ID_GLASS: usize = 520; // + індекс у gfx::GLASS
pub const ID_SETTINGS: usize = 20;
pub const ID_REFRESH: usize = 8;
pub const ID_UPDATE: usize = 10;
pub const ID_UPDATE_NOW: usize = 12;
pub const ID_UPDATE_SKIP: usize = 13;
pub const ID_HOVERBAR: usize = 9;
pub const ID_ACTIONS: usize = 11;
pub const ID_CARDHELP: usize = 14;
pub const ID_DETAILS: usize = 18;
pub const ID_NOMOUSE: usize = 19;
pub const ID_HELP: usize = 15;
pub const ID_AUTOUPD: usize = 16;
pub const ID_LAY_SAVE: usize = 17;
pub const ID_LSND: usize = 220; // 220 вимкнено, 221 гудок, 222 голос
pub const ID_WVIEW: usize = 230; // 230 значки, 231 перегляд
pub const ID_RECBTN: usize = 240; // 240 відкрити відео, 241 скопіювати шлях, 242 обидві дії
pub const ID_LAY: usize = 800; // + індекс: перейти на збережене розташування
pub const ID_LAY_DEL: usize = 850; // + індекс: видалити
pub const HELP_URL: &str = "https://github.com/sergiokapone/desktop-widget/blob/main/HELP.md";
pub const ID_MON: usize = 400; // 400 дублювати, 401.. монітори
pub const ID_MODE: usize = 300; // 300 вертикальний, 301 горизонтальний
pub const ID_LED: usize = 210; // 210 all, 211 removable, 212 off

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
/// пункт списку віджетів, який зараз тягнуть (ідентифікатор меню), або -1
static DRAG_SRC: AtomicIsize = AtomicIsize::new(-1);
/// над чим відпущено: індекс картки, -2 = нова колонка, -1 = ні над чим
static DRAG_DST: AtomicIsize = AtomicIsize::new(-1);
static DRAG_AFTER: AtomicBool = AtomicBool::new(false);

/// Результат перетягування: (що, куди, після цілі?); -2 = у нову крайню ліву колонку
pub fn take_move() -> Option<(usize, isize, bool)> {
    let s = DRAG_SRC.swap(-1, Ordering::SeqCst);
    let d = DRAG_DST.swap(-1, Ordering::SeqCst);
    if s < 0 || d == -1 {
        return None;
    }
    Some((s as usize - ID_SHOW, d, DRAG_AFTER.load(Ordering::SeqCst)))
}

/// WM_MENUDRAG: користувач почав тягнути пункт меню (меню з MNS_DRAGDROP)
pub fn on_menu_drag(wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let id = GetMenuItemID(HMENU(lp.0 as *mut core::ffi::c_void), wp.0 as i32) as usize;
        if (ID_SHOW..ID_SHOW + 100).contains(&id) {
            DRAG_SRC.store(id as isize, Ordering::SeqCst);
            DRAG_DST.store(-1, Ordering::SeqCst);
        }
    }
    LRESULT(0) // MND_CONTINUE
}

unsafe extern "system" fn line_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    DefWindowProcW(h, m, w, l)
}

/// Акцентний колір Windows (COLORREF 0x00BBGGRR); запасний - #0078D4
fn accent() -> u32 {
    use windows::Win32::System::Registry::*;
    unsafe {
        let mut v = 0u32;
        let mut n = 4u32;
        let r = RegGetValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent"), w!("AccentColorMenu"), RRF_RT_REG_DWORD, None, Some(&mut v as *mut u32 as *mut core::ffi::c_void), Some(&mut n));
        if r.is_ok() && v & 0x00FF_FFFF != 0 {
            v & 0x00FF_FFFF // реєстр зберігає ABGR, тож молодші 24 біти - вже BBGGRR
        } else {
            0x00D4_7800
        }
    }
}

/// Накладка поверх меню: суцільна лінія вставки (alpha = 255) або напівпрозора заливка цільового пункту
unsafe fn make_overlay(alpha: u8, color: u32) -> HWND {
    let hinst = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).unwrap();
    let name = if alpha == 255 { w!("DesktopWidgetDropLine") } else { w!("DesktopWidgetDropFill") };
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(line_proc),
        hInstance: hinst.into(),
        lpszClassName: name,
        hbrBackground: CreateSolidBrush(COLORREF(color)),
        ..Default::default()
    };
    RegisterClassExW(&wc);
    let mut ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
    if alpha != 255 {
        ex |= WS_EX_LAYERED;
    }
    let h = CreateWindowExW(ex, name, w!(""), WS_POPUP, 0, 0, 0, 0, None, None, Some(hinst.into()), None).unwrap_or_default();
    if alpha != 255 && !h.0.is_null() {
        let _ = SetLayeredWindowAttributes(h, COLORREF(0), alpha, LWA_ALPHA);
    }
    h
}

struct Drop {
    dst: isize,
    after: bool,
    rc: RECT,   // пункт під курсором
    line_y: i32, // де малювати лінію вставки
}

/// Що під курсором у списку
unsafe fn drop_at(menu: HMENU, src: isize) -> Option<Drop> {
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let mut idx = MenuItemFromPoint(None, menu, pt);
    if idx < 0 {
        return None;
    }
    let mut id = GetMenuItemID(menu, idx) as usize;
    let mut hdr = false;
    if id == 0 || (ID_HDR..ID_HDR + 10).contains(&id) {
        // розділювач або заголовок колонки: скидання на початок цієї колонки (перший пункт під ним)
        idx += 1;
        id = GetMenuItemID(menu, idx) as usize;
        hdr = true;
    }
    let mut rc = RECT::default();
    let _ = GetMenuItemRect(None, menu, idx as u32, &mut rc);
    if rc.right <= rc.left {
        return None;
    }
    if id == ID_NEWCOL {
        return Some(Drop { dst: -2, after: true, rc, line_y: rc.bottom });
    }
    if !(ID_SHOW..ID_SHOW + 100).contains(&id) || id as isize == src {
        return None;
    }
    let after = !hdr && pt.y > (rc.top + rc.bottom) / 2;
    Some(Drop { dst: (id - ID_SHOW) as isize, after, rc, line_y: if after { rc.bottom } else { rc.top } })
}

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
            let slot = if st.horiz { (*col).min(1) } else { *col };
            if prev_col != Some(slot) {
                if prev_col.is_some() {
                    sep(shows);
                }
                let name = match (st.horiz, slot) {
                    (true, 0) => "Верхній ряд",
                    (true, _) => "Нижній ряд",
                    (false, 0) => "Права колонка",
                    (false, 1) => "Ліва колонка",
                    _ => "Крайня ліва колонка",
                };
                let w = wide(name);
                let _ = AppendMenuW(shows, MF_STRING | MF_GRAYED, ID_HDR + slot as usize, PCWSTR(w.as_ptr()));
            }
            prev_col = Some(slot);
            add_ico(shows, ID_SHOW + idx, &format!("{label}   "), *on, k);
        }
        if st.far_empty && !st.horiz {
            sep(shows);
            let w = wide("\u{2B05}  Нова колонка: тягніть сюди");
            let _ = AppendMenuW(shows, MF_STRING | MF_GRAYED, ID_NEWCOL, PCWSTR(w.as_ptr()));
        }
        sep(shows);
        let w = wide("Тягніть пункт, щоб змінити колонку");
        let _ = AppendMenuW(shows, MF_STRING | MF_GRAYED, ID_HDR + 9, PCWSTR(w.as_ptr()));
        let mi = MENUINFO { cbSize: std::mem::size_of::<MENUINFO>() as u32, fMask: MIM_STYLE, dwStyle: MNS_DRAGDROP, ..Default::default() };
        let _ = SetMenuInfo(shows, &mi);
        let _ = SetMenuInfo(m, &mi);
        if st.only_shows {
            let (pt, r) = track(hwnd, shows, st.pos, Some(shows));
            let _ = DestroyMenu(shows);
            let _ = DestroyMenu(m);
            return (r, pt);
        }
        sub(m, shows, "Віджети");
        let mm = CreatePopupMenu().unwrap();
        add(mm, ID_MODE, "Вертикальний", !st.horiz);
        add(mm, ID_MODE + 1, "Горизонтальний", st.horiz);
        sub(m, mm, "Режим");
        let ly = CreatePopupMenu().unwrap();
        add(ly, ID_LAY_SAVE, "Зберегти поточне…", false);
        if !st.layouts.is_empty() {
            sep(ly);
            let ld = CreatePopupMenu().unwrap();
            for (i, (name, on)) in st.layouts.iter().enumerate() {
                let n = name.replace('&', "&&");
                add(ly, ID_LAY + i, &n, *on);
                add(ld, ID_LAY_DEL + i, &n, false);
            }
            sep(ly);
            sub(ly, ld, "Видалити");
        }
        sub(m, ly, "Розташування");
        add(m, ID_EDIT, "Перетягувати картки", st.edit);
        let th = CreatePopupMenu().unwrap();
        let cur = if crate::gfx::THEMES.iter().any(|t| t.0 == st.theme) { st.theme.as_str() } else { "auto" };
        for (i, (key, label)) in crate::gfx::THEMES.iter().enumerate() {
            if i == 3 {
                sep(th);
            }
            add(th, ID_THEME + i, label, cur == *key);
        }
        sep(th);
        let gl = CreatePopupMenu().unwrap();
        for (i, (v, label)) in crate::gfx::GLASS.iter().enumerate() {
            add(gl, ID_GLASS + i, label, st.glass == *v);
        }
        sub(th, gl, "Прозорість фону");
        sub(m, th, "Тема");
        let hv = CreatePopupMenu().unwrap();
        add(hv, ID_DETAILS, "Подробиці (розклад, графіки)", st.details);
        add(hv, ID_CARDHELP, "Довідка (значок «?»)", st.help);
        add(hv, ID_ACTIONS, "Значки дій", st.card_actions);
        add(hv, ID_HOVERBAR, "Панель кнопок угорі", st.hover_bar);
        sep(hv);
        add(hv, ID_NOMOUSE, "Не реагувати на мишу зовсім", st.no_mouse);
        sub(m, hv, "Реакція на мишу");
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
        // налаштування окремих карток - усі в одному підменю, щоб головне меню лишалось спільним для всього віджета
        let cm = CreatePopupMenu().unwrap();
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
        sub(cm, dm, "Диски");
        let ls = CreatePopupMenu().unwrap();
        add(ls, ID_LSND, "Вимкнено", matches!(st.light_sound.as_str(), "off" | "none" | ""));
        add(ls, ID_LSND + 1, "Гудок", st.light_sound == "beep");
        add(ls, ID_LSND + 2, "Голос", st.light_sound == "voice");
        let lt = CreatePopupMenu().unwrap();
        sub(lt, ls, "Звук перед відключенням");
        sub(cm, lt, "Світло");
        let wv = CreatePopupMenu().unwrap();
        add(wv, ID_WVIEW, "Значки", !st.win_preview);
        add(wv, ID_WVIEW + 1, "Одне вікно на всю картку", st.win_preview);
        sub(cm, wv, "Вікна");
        let rb = CreatePopupMenu().unwrap();
        for (i, name) in ["Відкриває відео", "Копіює шлях до файлу", "Відкриває відео й копіює шлях"].iter().enumerate() {
            add(rb, ID_RECBTN + i, name, st.rec_button == i);
        }
        let rm = CreatePopupMenu().unwrap();
        sub(rm, rb, "Кнопка після запису");
        sub(cm, rm, "Запис екрана");
        sub(m, cm, "Налаштування карток");
        add(m, ID_LOCK, "Заблокувати позицію", st.locked);
        add(m, ID_AUTOSTART, "Автозапуск з Windows", autostart_on());
        sep(m);
        add(m, ID_SETTINGS, "Налаштування…", false);
        add(m, ID_OPENCFG, "Відкрити config.json", false);
        add(m, ID_HELP, "Довідка: усі налаштування (GitHub)", false);
        add(m, ID_RESTART, "Перезапустити", false);
        add(m, ID_UPDATE, &format!("Перевірити оновлення (v{})", crate::update::VERSION), false);
        add(m, ID_AUTOUPD, "Оновлювати автоматично", st.auto_update);
        sep(m);
        add(m, ID_EXIT, "Вийти", false);
        let (pt, r) = track(hwnd, m, st.pos, Some(shows));
        let _ = DestroyMenu(m);
        (r, pt)
    }
}

/// Показує меню в точці (за замовчуванням біля курсора); повертає (лівий верх останнього відкритого вікна меню, пункт)
unsafe fn track(hwnd: HWND, m: HMENU, pos: Option<(i32, i32)>, shows: Option<HMENU>) -> ((i32, i32), usize) {
    use std::sync::Arc;
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    if let Some((x, y)) = pos {
        pt = POINT { x, y };
    }
    // поки меню відкрите, стежимо за його вікнами (#32768): після кліку треба знати, де стояло підменю;
    // заодно, коли тягнуть пункт списку віджетів, малюємо лінію вставки й запам'ятовуємо ціль
    DRAG_SRC.store(-1, Ordering::SeqCst);
    DRAG_DST.store(-1, Ordering::SeqCst);
    let (line, fill) = if shows.is_some() { (make_overlay(255, accent()), make_overlay(70, accent())) } else { (HWND::default(), HWND::default()) };
    let (line_h, fill_h, menu_h, owner) = (line.0 as isize, fill.0 as isize, shows.map_or(0, |h| h.0 as isize), hwnd.0 as isize);
    let stop = Arc::new(AtomicBool::new(false));
    let st2 = stop.clone();
    let th = std::thread::spawn(move || {
        let mut seen: Vec<(isize, (i32, i32))> = Vec::new();
        let mut shown = false;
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
            unsafe {
                let _ = EnumWindows(Some(cb), LPARAM(&mut v as *mut _ as isize));
            }
            for (h, r) in v {
                if let Some(e) = seen.iter_mut().find(|e| e.0 == h) {
                    e.1 = (r.left, r.top);
                } else {
                    seen.push((h, (r.left, r.top)));
                }
            }
            let src = DRAG_SRC.load(Ordering::SeqCst);
            if src >= 0 && menu_h != 0 {
                unsafe {
                    let ov = HWND(line_h as *mut core::ffi::c_void);
                    let fl = HWND(fill_h as *mut core::ffi::c_void);
                    match drop_at(HMENU(menu_h as *mut core::ffi::c_void), src) {
                        Some(d) => {
                            DRAG_DST.store(d.dst, Ordering::SeqCst);
                            DRAG_AFTER.store(d.after, Ordering::SeqCst);
                            let (x, w) = (d.rc.left, d.rc.right - d.rc.left);
                            let _ = SetWindowPos(fl, Some(HWND_TOPMOST), x, d.rc.top, w, d.rc.bottom - d.rc.top, SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS);
                            let _ = SetWindowPos(ov, Some(HWND_TOPMOST), x + 2, d.line_y - 1, w - 4, 3, SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS);
                            shown = true;
                        }
                        None => {
                            DRAG_DST.store(-1, Ordering::SeqCst);
                            if shown {
                                for h in [ov, fl] {
                                    let _ = SetWindowPos(h, None, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_HIDEWINDOW | SWP_ASYNCWINDOWPOS);
                                }
                                shown = false;
                            }
                        }
                    }
                    // кнопку відпущено: закриваємо меню самі (цільовий пункт ми вже знаємо)
                    if windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x01) as u16 & 0x8000 == 0 && DRAG_DST.load(Ordering::SeqCst) != -1 {
                        let _ = PostMessageW(Some(HWND(owner as *mut core::ffi::c_void)), WM_CANCELMODE, WPARAM(0), LPARAM(0));
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        seen.last().map(|e| e.1)
    });
    let _ = SetForegroundWindow(hwnd);
    let mut r = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, Some(0), hwnd, None);
    stop.store(true, Ordering::Relaxed);
    let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
    let last = th.join().ok().flatten().unwrap_or((pt.x, pt.y));
    for h in [line, fill] {
        if !h.0.is_null() {
            let _ = DestroyWindow(h);
        }
    }
    // тягнули пункт: це не клік, а переміщення (або нічого, якщо відпустили не над списком)
    if DRAG_SRC.load(Ordering::SeqCst) >= 0 {
        r = windows::core::BOOL(if DRAG_DST.load(Ordering::SeqCst) != -1 { ID_MOVE as i32 } else { 0 });
    }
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

#[cfg(test)]
mod hotkey_tests {
    use super::*;

    #[test]
    fn parse() {
        assert_eq!(parse_hotkey("Ctrl+Alt+W"), Some((3, 0x57)));
        assert_eq!(parse_hotkey(" win + shift + f9 "), Some((12, 0x78)));
        assert_eq!(parse_hotkey("F12"), Some((0, 0x7B)));
        for bad in ["W", "Ctrl", "Ctrl+A+B", "Ctrl+F99", "Ctrl+??", ""] {
            assert_eq!(parse_hotkey(bad), None, "{bad}");
        }
    }
}
