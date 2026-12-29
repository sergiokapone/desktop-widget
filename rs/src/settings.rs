//! Вікно «Налаштування»: найнеобхідніше з config.json без ручної правки JSON. Пишуться лише змінені поля.

use crate::cfg::Cfg;
use crate::gfx::{hex, Pal, GLASS, THEMES};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Mutex;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::Controls::Dialogs::{ChooseColorW, GetOpenFileNameW, CC_ENABLEHOOK, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OPENFILENAMEW};
use windows::Win32::UI::WindowsAndMessaging::*;

const CITY: u16 = 100;
const REGION: u16 = 101;
const QUEUE: u16 = 102;
const CHANNEL: u16 = 103;
const ALERT: u16 = 104;
const TOKEN: u16 = 105;
const CALS: u16 = 106;
const RATES: u16 = 107;
const ARXIV: u16 = 108;
const LOSTFILM: u16 = 109;
const HOTKEY: u16 = 110;
const THEME: u16 = 111;
const GLASSC: u16 = 112;
const BG: u16 = 113;
const TEXT: u16 = 114;
const ACCENT: u16 = 115;
const TSOUND: u16 = 116;
const LSOUND: u16 = 117;
const LMIN: u16 = 118;
const LHOURS: u16 = 119;
const COORDS: u16 = 120;
const PLAY: u16 = 30; // PLAY + 0 таймер, PLAY + 1 світло: прослухати
const FIND_COORDS: u16 = 32; // пошук координат за назвою міста
/// Готові сигнали; далі в списку йдуть вибраний .wav (якщо є) і «Свій файл…»
const SOUNDS: [(&str, &str); 3] = [("off", "Вимкнено"), ("beep", "Гудок"), ("voice", "Голос")];
const PICK: u16 = 20; // PICK + (id - BG): кнопки вибору кольору
const TITLE: &str = "Налаштування віджета";
pub const PREVIEW_MSG: usize = 0x4457_5056; // dwData повідомлення WM_COPYDATA з попереднім виглядом

/// Поле: (ідентифікатор, ключ config.json, типове значення)
const FIELDS: [(u16, &str, &str); 15] = [
    (TSOUND, "timerSound", "beep"),
    (LSOUND, "lightSound", "off"),
    (LMIN, "lightSoundMin", "5"),
    (LHOURS, "lightSoundHours", "8-22"),
    (CITY, "city", "Київ"),
    (REGION, "lightRegion", "kyiv-region"),
    (QUEUE, "lightQueue", ""),
    (CHANNEL, "lightChannel", ""),
    (ALERT, "alertRegion", "м. Київ"),
    (TOKEN, "alertToken", ""),
    (CALS, "calendars", ""),
    (RATES, "rates", ""),
    (ARXIV, "arxiv", ""),
    (LOSTFILM, "lostfilm", ""),
    (HOTKEY, "hotkey", crate::shell::HOTKEY_DEFAULT),
];
const COLORS: [(u16, &str); 3] = [(BG, "bg"), (TEXT, "text"), (ACCENT, "accent")];

#[derive(Default)]
struct State {
    start: Vec<(u16, String)>, // початкові значення всіх полів
    end: Vec<(u16, String)>,   // значення після «Зберегти»
    coords: Option<(f64, f64)>,
    looked_up_city: Option<String>, // для якого міста вже натискали «Знайти»
    oblast: Option<(String, String)>, // (alertRegion, його область), якщо вписано не область
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// (вікно налаштувань, шлях до конфігу) - для попереднього вигляду
static TARGET: Mutex<(isize, String)> = Mutex::new((0, String::new()));

/// Показує запущеному віджету вибраний вигляд, нічого не записуючи; None - повернути як у config.json
fn send_preview(look: Option<Value>) {
    let Ok((dlg, path)) = TARGET.lock().map(|t| t.clone()) else { return };
    let mut j = look.unwrap_or_else(|| json!({ "off": true }));
    j["path"] = json!(path);
    let s = j.to_string();
    let data = COPYDATASTRUCT { dwData: PREVIEW_MSG, cbData: s.len() as u32, lpData: s.as_ptr() as *mut core::ffi::c_void };
    unsafe {
        let mut prev = None;
        while let Ok(h) = FindWindowExW(None, prev, w!("DesktopWidgetRs"), PCWSTR::null()) {
            SendMessageTimeoutW(h, WM_COPYDATA, WPARAM(dlg as usize), LPARAM(&data as *const _ as isize), SMTO_ABORTIFHUNG, 500, None);
            prev = Some(h);
        }
    }
}

/// Вигляд за поточними полями вікна; незакінчений код кольору пропускаємо
unsafe fn preview(h: HWND, live: Option<(u16, String)>) {
    let sel = |id: u16| SendDlgItemMessageW(h, id as i32, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0.max(0) as usize;
    let mut colors = serde_json::Map::new();
    for (id, key) in COLORS {
        let s = match &live {
            Some((i, c)) if *i == id => c.clone(),
            _ => get_text(h, id).trim().to_string(),
        };
        if !is_color(&s) {
            return;
        }
        colors.insert(key.into(), json!(s));
    }
    // поки відкрита палітра, показуємо свою тему, хоч би що було в списку
    let theme = if live.is_some() { "custom" } else { THEMES[sel(THEME).min(THEMES.len() - 1)].0 };
    send_preview(Some(json!({ "theme": theme, "themeColors": colors, "glassAlpha": GLASS[sel(GLASSC).min(GLASS.len() - 1)].0 })));
}

/// Гачок системної палітри: щойно міняються поля R, G, B (706-708), перефарбовуємо віджет
unsafe extern "system" fn color_hook(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> usize {
    static FIELD: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
    use std::sync::atomic::Ordering::SeqCst;
    if m == WM_INITDIALOG {
        let cc = &*(l.0 as *const CHOOSECOLORW);
        FIELD.store(cc.lCustData.0, SeqCst);
    } else if m == WM_COMMAND && (706..=708).contains(&(w.0 & 0xFFFF)) && (w.0 >> 16) as u32 == EN_UPDATE {
        let v = |id: i32| GetDlgItemInt(h, id, None, false).min(255);
        let c = format!("#{:02X}{:02X}{:02X}", v(706), v(707), v(708));
        if let Ok(owner) = GetParent(h).or_else(|_| GetWindow(h, GW_OWNER)) {
            preview(owner, Some((FIELD.load(SeqCst) as u16, c)));
        }
    }
    0
}

fn is_sound(id: u16) -> bool {
    id == TSOUND || id == LSOUND
}

/// Свої .wav таймера й світла (порожньо - не вибрано)
static FILES: Mutex<[String; 2]> = Mutex::new([String::new(), String::new()]);

fn own_file(id: u16) -> String {
    FILES.lock().map(|f| f[(id == LSOUND) as usize].clone()).unwrap_or_default()
}

/// Заповнює список сигналів і вибирає mode
unsafe fn fill_sound(h: HWND, id: u16, mode: &str) {
    let low = mode.to_lowercase();
    let preset = SOUNDS.iter().position(|s| s.0 == low || (s.0 == "off" && matches!(low.as_str(), "" | "none")));
    if preset.is_none() {
        if let Ok(mut f) = FILES.lock() {
            f[(id == LSOUND) as usize] = mode.to_string();
        }
    }
    let file = own_file(id);
    let mut items: Vec<String> = SOUNDS.iter().map(|s| s.1.to_string()).collect();
    if !file.is_empty() {
        items.push(Path::new(&file).file_name().map_or(file.clone(), |n| n.to_string_lossy().into_owned()));
    }
    items.push("Свій файл…".into());
    SendDlgItemMessageW(h, id as i32, CB_RESETCONTENT, WPARAM(0), LPARAM(0));
    for it in items {
        let mut t = crate::shell::wide(&it);
        SendDlgItemMessageW(h, id as i32, CB_ADDSTRING, WPARAM(0), LPARAM(PWSTR(t.as_mut_ptr()).0 as isize));
    }
    SendDlgItemMessageW(h, id as i32, CB_SETCURSEL, WPARAM(preset.unwrap_or(SOUNDS.len())), LPARAM(0));
}

/// Значення списку для config.json
unsafe fn sound_value(h: HWND, id: u16) -> String {
    let i = SendDlgItemMessageW(h, id as i32, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0.max(0) as usize;
    SOUNDS.get(i).map_or_else(|| own_file(id), |s| s.0.to_string())
}

/// Вибрано «Свій файл…»: питаємо .wav; скасували - повертаємо попередній вибір
unsafe fn sound_picked(h: HWND, id: u16) {
    let last = SendDlgItemMessageW(h, id as i32, CB_GETCOUNT, WPARAM(0), LPARAM(0)).0 - 1;
    if SendDlgItemMessageW(h, id as i32, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0 != last {
        return;
    }
    let mut buf = vec![0u16; 1024];
    let filter = crate::shell::wide("Звук WAV\0*.wav\0");
    let mut o = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: h,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    if GetOpenFileNameW(&mut o).as_bool() {
        let n = buf.iter().position(|c| *c == 0).unwrap_or(0);
        fill_sound(h, id, &String::from_utf16_lossy(&buf[..n]));
    } else {
        let before = STATE.lock().ok().and_then(|g| g.as_ref().map(|s| val(&s.start, id).to_string())).unwrap_or_default();
        let file = own_file(id);
        fill_sound(h, id, if file.is_empty() { &before } else { &file });
    }
}

/// Кнопка ▶: той самий сигнал, що його зіграє картка
unsafe fn play_sound(h: HWND, id: u16) {
    let Ok((_, path)) = TARGET.lock().map(|t| t.clone()) else { return };
    let cfg = Cfg::load(Path::new(&path));
    let (say_key, say, wav) = if id == TSOUND { ("timerSay", "Час вийшов", "sounds\\timer.wav") } else { ("lightSay", "Увага! Скоро вимкнуть світло", "sounds\\light.wav") };
    let root = Path::new(&path).parent().unwrap_or(Path::new("."));
    crate::alarm::stop();
    crate::alarm::play(&sound_value(h, id), &cfg.s("timerVoice", ""), &cfg.s(say_key, say), 3, &root.join(wav));
}

fn is_list(id: u16) -> bool {
    matches!(id, CALS | RATES | ARXIV | LOSTFILM)
}

fn fmt_coords(lat: f64, lon: f64) -> String {
    format!("{lat}, {lon}")
}

/// Розбирає GPS-координати: «51.050224, 30.855243», «51.050224 30.855243», «51,050224; 30,855243» тощо
fn parse_coords(s: &str) -> Option<(f64, f64)> {
    let s = s.trim();
    let (a, b) = if s.contains(';') {
        let mut it = s.split(';').map(str::trim).filter(|p| !p.is_empty());
        let (a, b) = (it.next()?, it.next()?);
        if it.next().is_some() {
            return None;
        }
        (a.replace(',', "."), b.replace(',', "."))
    } else if s.matches(',').count() == 1 && s.contains('.') {
        let (a, b) = s.split_once(',')?;
        (a.trim().to_string(), b.trim().to_string())
    } else {
        let mut it = s.split_whitespace();
        let (a, b) = (it.next()?, it.next()?);
        if it.next().is_some() {
            return None;
        }
        (a.trim_end_matches(',').replace(',', "."), b.trim_end_matches(',').replace(',', "."))
    };
    let (lat, lon) = (a.parse::<f64>().ok()?, b.parse::<f64>().ok()?);
    (lat.is_finite() && lon.is_finite() && (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon)).then_some((lat, lon))
}

/// Значення всіх полів вікна за конфігом (списки: календарі по рядках, решта через кому)
fn read(cfg: &Cfg) -> Vec<(u16, String)> {
    let mut v: Vec<(u16, String)> = FIELDS
        .iter()
        .map(|&(id, key, def)| {
            let s = if is_list(id) {
                cfg.strs(key).join(if id == CALS { "\r\n" } else { ", " })
            } else if id == REGION {
                crate::cards::light::region_label(&cfg.s(key, def))
            } else {
                cfg.s(key, def)
            };
            (id, s)
        })
        .collect();
    v.push((COORDS, fmt_coords(cfg.f("lat", 50.4501), cfg.f("lon", 30.5234))));
    let theme = cfg.s("theme", "auto").to_lowercase();
    v.push((THEME, THEMES.iter().position(|t| t.0 == theme).unwrap_or(0).to_string()));
    let ga = cfg.i("glassAlpha", 200);
    v.push((GLASSC, GLASS.iter().enumerate().min_by_key(|(_, g)| (g.0 - ga).abs()).map_or(2, |g| g.0).to_string()));
    let pal = Pal::preset("amber").map(|p| [p.bg, p.text, p.accent]).unwrap_or_default();
    for (i, (id, key)) in COLORS.iter().enumerate() {
        let def = format!("#{:02X}{:02X}{:02X}", pal[i][0], pal[i][1], pal[i][2]);
        let s = cfg.get("themeColors").and_then(|c| c.get(key)).and_then(|c| c.as_str()).map(str::to_string);
        v.push((*id, s.unwrap_or(def)));
    }
    v
}

fn val(v: &[(u16, String)], id: u16) -> &str {
    v.iter().find(|x| x.0 == id).map_or("", |x| x.1.as_str())
}

/// Переносить у конфіг лише те, що у вікні змінили
fn apply(c: &mut Value, start: &[(u16, String)], end: &[(u16, String)], coords: Option<(f64, f64)>) -> bool {
    let changed = |id: u16| val(start, id) != val(end, id);
    let mut any = false;
    for &(id, key, _) in FIELDS.iter().filter(|f| changed(f.0)) {
        let s = val(end, id).trim();
        c[key] = if let (LMIN, Ok(n)) = (id, s.parse::<u32>()) {
            json!(n)
        } else if id == REGION {
            json!(crate::cards::light::region_slug(s))
        } else if is_list(id) {
            let sep: &[char] = if id == CALS { &['\r', '\n'] } else if id == LOSTFILM { &[','] } else { &[',', ' ', ';'] };
            json!(s.split(sep).map(str::trim).filter(|x| !x.is_empty()).map(|x| if id == RATES { x.to_uppercase() } else { x.to_string() }).collect::<Vec<_>>())
        } else {
            json!(s)
        };
        any = true;
    }
    if let Some((lat, lon)) = coords {
        c["lat"] = json!(lat);
        c["lon"] = json!(lon);
        any = true;
    }
    let num = |id: u16| val(end, id).parse::<usize>().unwrap_or(0);
    if changed(THEME) {
        c["theme"] = json!(THEMES[num(THEME).min(THEMES.len() - 1)].0);
        any = true;
    }
    if changed(GLASSC) {
        c["glassAlpha"] = json!(GLASS[num(GLASSC).min(GLASS.len() - 1)].0);
        any = true;
    }
    let custom = THEMES[num(THEME).min(THEMES.len() - 1)].0 == "custom";
    if COLORS.iter().any(|x| changed(x.0)) || (custom && c.get("themeColors").is_none()) {
        c["themeColors"] = json!({ "bg": val(end, BG).trim(), "text": val(end, TEXT).trim(), "accent": val(end, ACCENT).trim() });
        any = true;
    }
    any
}

/// Область з відповіді геокодера у тому вигляді, як її називають джерела тривог
fn region_of(admin1: &str) -> Option<&'static str> {
    let a = admin1.trim().to_lowercase();
    let a = if a == "місто київ" { "м. київ".to_string() } else { a };
    crate::cards::alert::REGIONS.iter().copied().find(|r| {
        let rl = r.to_lowercase();
        rl == a || rl == format!("{a} область")
    })
}

struct Place {
    lat: f64,
    lon: f64,
    region: Option<&'static str>,
}

/// Серед результатів геокодера віддаємо перевагу Україні, інакше беремо перший світовий
fn pick_result(j: &Value) -> Option<&Value> {
    let arr = j["results"].as_array()?;
    arr.iter().find(|r| r["country_code"].as_str() == Some("UA")).or_else(|| arr.first())
}

fn geocode(city: &str) -> Result<Place, String> {
    let agent = ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(10)).build();
    let body = agent
        .get("https://geocoding-api.open-meteo.com/v1/search")
        .query("name", city)
        .query("count", "10")
        .query("language", "uk")
        .call()
        .map_err(|e| format!("Не вдалось перевірити місто: {e}"))?
        .into_string()
        .map_err(|e| e.to_string())?;
    let j: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    let r = pick_result(&j).ok_or_else(|| format!("Місто «{city}» не знайдено"))?;
    let (lat, lon) = r["latitude"].as_f64().zip(r["longitude"].as_f64()).ok_or_else(|| format!("Місто «{city}» не знайдено"))?;
    let ua = r["country_code"].as_str() == Some("UA");
    Ok(Place { lat, lon, region: r["admin1"].as_str().filter(|_| ua).and_then(region_of) })
}

/// Кнопка «Знайти»: підставляє координати за назвою міста (і область тривоги, якщо її не чіпали)
unsafe fn find_coords(h: HWND) {
    let city = get_text(h, CITY).trim().to_string();
    if city.is_empty() {
        warn(h, "Впишіть назву міста для пошуку координат.");
        return;
    }
    match geocode(&city) {
        Ok(p) => {
            set_text(h, COORDS, &fmt_coords(p.lat, p.lon));
            let alert_start = STATE.lock().ok().and_then(|g| g.as_ref().map(|s| val(&s.start, ALERT).to_string())).unwrap_or_default();
            if let Some(r) = p.region {
                if get_text(h, ALERT).trim() == alert_start.trim() {
                    set_text(h, ALERT, r);
                }
            }
            if let Ok(mut g) = STATE.lock() {
                if let Some(st) = g.as_mut() {
                    st.looked_up_city = Some(city);
                }
            }
        }
        Err(e) => warn(h, &format!("{e}. Координати можна вписати вручну (наприклад: 50.4501, 30.5234).")),
    }
}

unsafe fn warn(h: HWND, text: &str) {
    MessageBoxW(Some(h), &windows::core::HSTRING::from(text), w!("Desktop Widget"), MB_OK | MB_ICONWARNING);
}

unsafe fn get_text(h: HWND, id: u16) -> String {
    let mut b = vec![0u16; 8192];
    let n = GetDlgItemTextW(h, id as i32, &mut b) as usize;
    String::from_utf16_lossy(&b[..n])
}

unsafe fn set_text(h: HWND, id: u16, s: &str) {
    let t = crate::shell::wide(s);
    let _ = SetDlgItemTextW(h, id as i32, PCWSTR(t.as_ptr()));
}

fn is_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

unsafe fn pick_color(h: HWND, id: u16) {
    static CUSTOM: Mutex<[u32; 16]> = Mutex::new([0x00FF_FFFF; 16]);
    let Ok(mut custom) = CUSTOM.lock() else { return };
    let c = hex(get_text(h, id).trim());
    let mut cc = CHOOSECOLORW {
        lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: h,
        rgbResult: COLORREF(c[0] as u32 | (c[1] as u32) << 8 | (c[2] as u32) << 16),
        lpCustColors: custom.as_mut_ptr() as *mut COLORREF,
        Flags: CC_RGBINIT | CC_FULLOPEN | CC_ENABLEHOOK,
        lpfnHook: Some(color_hook),
        lCustData: LPARAM(id as isize),
        ..Default::default()
    };
    if ChooseColorW(&mut cc).as_bool() {
        let v = cc.rgbResult.0;
        set_text(h, id, &format!("#{:02X}{:02X}{:02X}", v & 255, (v >> 8) & 255, (v >> 16) & 255));
        // вибраний колір має сенс лише у своїй палітрі: перемикаємо тему
        let custom = THEMES.iter().position(|t| t.0 == "custom").unwrap_or(0);
        SendDlgItemMessageW(h, THEME as i32, CB_SETCURSEL, WPARAM(custom), LPARAM(0));
    }
    preview(h, None); // «Скасувати» в палітрі повертає попередній вигляд
}

/// «Зберегти»: читає поля, перевіряє; false - вікно лишається відкритим
unsafe fn collect(h: HWND) -> bool {
    let Ok(mut g) = STATE.lock() else { return true };
    let Some(st) = g.as_mut() else { return true };
    st.end = st
        .start
        .iter()
        .map(|&(id, _)| {
            let s = if id == THEME || id == GLASSC { SendDlgItemMessageW(h, id as i32, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0.max(0).to_string() } else if is_sound(id) { sound_value(h, id) } else { get_text(h, id) };
            (id, s)
        })
        .collect();
    let key = val(&st.end, HOTKEY).trim();
    if !key.is_empty() && crate::shell::parse_hotkey(key).is_none() {
        warn(h, "Гарячу клавішу не розпізнано. Приклади: Ctrl+Alt+W, Win+Shift+F9. Порожнє поле - вимкнути.");
        return false;
    }
    if COLORS.iter().any(|x| !is_color(val(&st.end, x.0).trim())) {
        warn(h, "Колір задається як #RRGGBB, наприклад #1B1B1D.");
        return false;
    }
    st.coords = None;
    let coords_raw = val(&st.end, COORDS).trim().to_string();
    let coords_changed = coords_raw != val(&st.start, COORDS).trim();
    let city = val(&st.end, CITY).trim().to_string();
    let city_changed = city != val(&st.start, CITY).trim();
    if coords_raw.is_empty() {
        if city.is_empty() {
            warn(h, "Вкажіть координати (наприклад: 50.4501, 30.5234) або впишіть місто й натисніть «Знайти».");
            return false;
        }
        match geocode(&city) {
            Ok(p) => {
                st.coords = Some((p.lat, p.lon));
                if let (Some(r), true) = (p.region, val(&st.start, ALERT) == val(&st.end, ALERT)) {
                    if let Some(x) = st.end.iter_mut().find(|x| x.0 == ALERT) {
                        x.1 = r.to_string();
                    }
                }
            }
            Err(e) => {
                warn(h, &format!("{e}. Координати можна вписати вручну (наприклад: 50.4501, 30.5234)."));
                return false;
            }
        }
    } else if coords_changed {
        match parse_coords(&coords_raw) {
            Some(c) => st.coords = Some(c),
            None => {
                warn(h, "Координати не розпізнано. Формат: широта, довгота — наприклад: 50.4501, 30.5234.");
                return false;
            }
        }
    } else if city_changed && !city.is_empty() && st.looked_up_city.as_deref() != Some(city.as_str()) {
        // назва змінилась, а координати лишились старі: уточнюємо, чи шукати нові, щоб не затирати ручні координати
        let q = format!("Назву міста змінено, а координати залишились попередні.\nОновити координати за назвою «{city}»?");
        if MessageBoxW(Some(h), &windows::core::HSTRING::from(q), w!("Desktop Widget"), MB_YESNO | MB_ICONQUESTION) == IDYES {
            match geocode(&city) {
                Ok(p) => {
                    st.coords = Some((p.lat, p.lon));
                    if let (Some(r), true) = (p.region, val(&st.start, ALERT) == val(&st.end, ALERT)) {
                        if let Some(x) = st.end.iter_mut().find(|x| x.0 == ALERT) {
                            x.1 = r.to_string();
                        }
                    }
                }
                Err(e) => {
                    warn(h, &format!("{e}. Координати можна вписати вручну (наприклад: 50.4501, 30.5234)."));
                    return false;
                }
            }
        }
    }
    // вписано не область зі списку: знаходимо її область, а заодно відсіюємо помилки в назві
    let alert = val(&st.end, ALERT).trim().to_string();
    st.oblast = None;
    let listed = crate::cards::alert::REGIONS.contains(&alert.as_str()) || alert == "Київ";
    let smaller = alert.ends_with("район") || alert.ends_with("громада");
    if alert != val(&st.start, ALERT) && !alert.is_empty() && !listed && !smaller {
        match geocode(alert.trim_start_matches("м.").trim()) {
            Ok(Place { region: Some(r), .. }) => st.oblast = Some((alert, r.to_string())),
            _ => {
                warn(h, "Тривога: такого міста не знайдено. Виберіть область зі списку або впишіть місто точно.");
                return false;
            }
        }
    }
    true
}

unsafe extern "system" fn dlg_proc(h: HWND, m: u32, w: WPARAM, _: LPARAM) -> isize {
    match m {
        WM_INITDIALOG => {
            let start = STATE.lock().ok().and_then(|g| g.as_ref().map(|s| s.start.clone())).unwrap_or_default();
            for (id, items) in [(THEME, THEMES.iter().map(|t| t.1).collect::<Vec<_>>()), (GLASSC, GLASS.iter().map(|g| g.1).collect())] {
                for it in items {
                    let mut t = crate::shell::wide(it);
                    SendDlgItemMessageW(h, id as i32, CB_ADDSTRING, WPARAM(0), LPARAM(PWSTR(t.as_mut_ptr()).0 as isize));
                }
            }
            for it in crate::cards::light::REGIONS {
                let mut t = crate::shell::wide(it.1);
                SendDlgItemMessageW(h, REGION as i32, CB_ADDSTRING, WPARAM(0), LPARAM(PWSTR(t.as_mut_ptr()).0 as isize));
            }
            for it in crate::cards::alert::REGIONS {
                let mut t = crate::shell::wide(it);
                SendDlgItemMessageW(h, ALERT as i32, CB_ADDSTRING, WPARAM(0), LPARAM(PWSTR(t.as_mut_ptr()).0 as isize));
            }
            for (id, s) in &start {
                if *id == THEME || *id == GLASSC {
                    SendDlgItemMessageW(h, *id as i32, CB_SETCURSEL, WPARAM(s.parse().unwrap_or(0)), LPARAM(0));
                } else if is_sound(*id) {
                    fill_sound(h, *id, s);
                } else {
                    set_text(h, *id, s);
                }
            }
            if let Ok(mut t) = TARGET.lock() {
                t.0 = h.0 as isize;
            }
            let _ = SetForegroundWindow(h);
            1
        }
        WM_COMMAND => {
            let id = (w.0 & 0xFFFF) as u16;
            if id == 1 {
                if collect(h) {
                    let _ = EndDialog(h, 1);
                }
                1
            } else if id == 2 {
                let _ = EndDialog(h, 0);
                1
            } else if (PICK..PICK + 3).contains(&id) {
                pick_color(h, BG + (id - PICK));
                1
            } else if id == PLAY || id == PLAY + 1 {
                play_sound(h, if id == PLAY { TSOUND } else { LSOUND });
                1
            } else if id == FIND_COORDS {
                find_coords(h);
                1
            } else {
                let note = (w.0 >> 16) as u32;
                if is_sound(id) && note == CBN_SELCHANGE {
                    sound_picked(h, id);
                }
                let color = COLORS.iter().any(|c| c.0 == id) && note == EN_CHANGE;
                let list = (id == THEME || id == GLASSC) && note == CBN_SELCHANGE;
                // EN_CHANGE приходить і під час заповнення вікна: тоді TARGET ще порожній
                if (color || list) && TARGET.lock().map_or(false, |t| t.0 != 0) {
                    preview(h, None);
                }
                0
            }
        }
        _ => 0,
    }
}

/// DLGTEMPLATE у пам'яті: слова по 16 біт, кожен елемент вирівняно на 4 байти
struct Tpl {
    t: Vec<u16>,
    n: u16,
}

impl Tpl {
    fn dword(&mut self, v: u32) {
        self.t.extend([v as u16, (v >> 16) as u16]);
    }
    fn item(&mut self, style: u32, rect: [u16; 4], id: u16, class: u16, text: &str) {
        if self.t.len() % 2 == 1 {
            self.t.push(0);
        }
        self.dword(style | WS_CHILD.0 | WS_VISIBLE.0);
        self.dword(0);
        self.t.extend(rect);
        self.t.extend([id, 0xFFFF, class]);
        self.t.extend(crate::shell::wide(text));
        self.t.push(0);
        self.n += 1;
    }
}

const BUTTON: u16 = 0x80;
const EDIT: u16 = 0x81;
const STATIC: u16 = 0x82;
const COMBO: u16 = 0x85;

fn template() -> Vec<u32> {
    let mut d = Tpl { t: Vec::new(), n: 0 };
    d.dword(WS_POPUP.0 | WS_CAPTION.0 | WS_SYSMENU.0 | (DS_MODALFRAME | DS_CENTER | DS_SETFONT) as u32);
    d.dword(WS_EX_TOPMOST.0);
    d.t.extend([0, 0, 0, 320, 0, 0, 0]); // елементів і висоту впишемо наприкінці
    d.t.extend(crate::shell::wide(TITLE));
    d.t.push(9);
    d.t.extend(crate::shell::wide("Segoe UI"));

    let tab = WS_TABSTOP.0;
    let edit = tab | WS_BORDER.0 | ES_AUTOHSCROLL as u32;
    let (lx, lw, x, cw) = (8u16, 104u16, 116u16, 196u16);
    let mut y = 8u16;
    d.item(0, [lx, y + 2, lw, 10], 0xFFFF, STATIC, "Координати (lat, lon)");
    d.item(edit, [x, y, cw, 13], COORDS, EDIT, "");
    y += 17;
    d.item(0, [lx, y + 2, lw, 10], 0xFFFF, STATIC, "Місто (підпис на картці)");
    d.item(edit, [x, y, cw - 40, 13], CITY, EDIT, "");
    d.item(tab, [x + cw - 36, y, 36, 13], FIND_COORDS, BUTTON, "Знайти");
    y += 17;
    let rows: [(u16, &str, u32); 5] = [
        (REGION, "Світло: область", edit),
        (QUEUE, "Світло: черга (5.1)", edit),
        (CHANNEL, "Світло: Telegram-канал", edit),
        (ALERT, "Тривога (за містом)", edit),
        (TOKEN, "Токен alerts.in.ua", edit | ES_PASSWORD as u32),
    ];
    for (id, label, style) in rows {
        d.item(0, [lx, y + 2, lw, 10], 0xFFFF, STATIC, label);
        if id == ALERT || id == REGION {
            d.item(tab | WS_VSCROLL.0 | (CBS_DROPDOWN | CBS_AUTOHSCROLL) as u32, [x, y, cw, 140], id, COMBO, "");
        } else {
            d.item(style, [x, y, cw, 13], id, EDIT, "");
        }
        y += 17;
    }
    d.item(0, [lx, y + 2, lw, 30], 0xFFFF, STATIC, "Календарі: посилання iCal, по одному в рядку");
    d.item(tab | WS_BORDER.0 | WS_VSCROLL.0 | (ES_MULTILINE | ES_WANTRETURN | ES_AUTOHSCROLL | ES_AUTOVSCROLL) as u32, [x, y, cw, 36], CALS, EDIT, "");
    y += 40;
    for (id, label) in [(RATES, "Курси НБУ (USD, EUR, XAU)"), (ARXIV, "arXiv: категорії"), (LOSTFILM, "LostFilm: серіали"), (HOTKEY, "Гаряча клавіша")] {
        d.item(0, [lx, y + 2, lw, 10], 0xFFFF, STATIC, label);
        d.item(edit, [x, y, cw, 13], id, EDIT, "");
        y += 17;
    }
    for (id, label) in [(THEME, "Тема"), (GLASSC, "Прозорість фону")] {
        d.item(0, [lx, y + 2, lw, 10], 0xFFFF, STATIC, label);
        d.item(tab | WS_VSCROLL.0 | CBS_DROPDOWNLIST as u32, [x, y, cw, 140], id, COMBO, "");
        y += 17;
    }
    for (i, (id, label)) in [(TSOUND, "Звук таймера"), (LSOUND, "Звук перед відключенням")].into_iter().enumerate() {
        d.item(0, [lx, y + 2, lw, 10], 0xFFFF, STATIC, label);
        d.item(tab | WS_VSCROLL.0 | CBS_DROPDOWNLIST as u32, [x, y, cw - 20, 90], id, COMBO, "");
        d.item(tab, [x + cw - 16, y, 16, 13], PLAY + i as u16, BUTTON, "▶");
        y += 17;
    }
    d.item(0, [lx, y + 2, lw, 10], 0xFFFF, STATIC, "Відключення: за скільки хв");
    d.item(edit, [x, y, 45, 13], LMIN, EDIT, "");
    d.item(0, [x + 55, y + 2, 70, 10], 0xFFFF, STATIC, "звук о годинах");
    d.item(edit, [x + 126, y, 70, 13], LHOURS, EDIT, "");
    y += 17;
    d.item(0, [lx, y + 2, lw, 10], 0xFFFF, STATIC, "Свої кольори: тло, текст, акцент");
    for (i, (id, _)) in COLORS.iter().enumerate() {
        let cx = x + i as u16 * 67;
        d.item(edit, [cx, y, 45, 13], *id, EDIT, "");
        d.item(tab, [cx + 46, y, 16, 13], PICK + i as u16, BUTTON, "…");
    }
    y += 22;
    d.item(tab | BS_DEFPUSHBUTTON as u32, [204, y, 52, 15], 1, BUTTON, "Зберегти");
    d.item(tab, [260, y, 52, 15], 2, BUTTON, "Скасувати");
    y += 22;
    d.t[4] = d.n;
    d.t[8] = y;
    d.t.chunks(2).map(|c| c[0] as u32 | (c.get(1).copied().unwrap_or(0) as u32) << 16).collect()
}

/// Показує вікно й записує зміни. true - config.json змінено; Err - чому не вдалось
pub fn run(path: &Path) -> Result<bool, String> {
    // друге вікно не відкриваємо: піднімаємо вже відкрите
    let title = crate::shell::wide(TITLE);
    if let Ok(h) = unsafe { FindWindowW(w!("#32770"), PCWSTR(title.as_ptr())) } {
        unsafe {
            let _ = SetForegroundWindow(h);
        }
        return Ok(false);
    }
    *TARGET.lock().map_err(|e| e.to_string())? = (0, path.display().to_string());
    let cfg = Cfg::load(path);
    if cfg.broken {
        return Err("У config.json помилка: спершу виправте її (меню › «Відкрити config.json»).".into());
    }
    let start = read(&cfg);
    *STATE.lock().map_err(|e| e.to_string())? = Some(State { start, ..Default::default() });
    let buf = template();
    let r = unsafe {
        let hi = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).map_err(|e| e.to_string())?;
        DialogBoxIndirectParamW(Some(hi.into()), buf.as_ptr() as *const DLGTEMPLATE, None, Some(dlg_proc), LPARAM(0))
    };
    crate::alarm::stop();
    let st = STATE.lock().map_err(|e| e.to_string())?.take().unwrap_or_default();
    if r != 1 {
        send_preview(None);
        return Ok(false);
    }
    // читаємо файл заново: поки вікно було відкрите, його міг змінити віджет чи редактор
    let mut cfg = Cfg::load(path);
    let mut any = apply(&mut cfg.v, &st.start, &st.end, st.coords);
    if let Some((region, oblast)) = &st.oblast {
        cfg.v["alertOblast"] = json!({ "region": region, "oblast": oblast });
        any = true;
    }
    if any {
        cfg.save()?; // віджет перезапуститься сам, попередній вигляд тримається до того
    } else {
        send_preview(None);
    }
    Ok(any)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geocoder_regions() {
        assert_eq!(region_of("Місто Київ"), Some("м. Київ"));
        assert_eq!(region_of("Львівська Область"), Some("Львівська область"));
        assert_eq!(region_of("Чернігівська"), Some("Чернігівська область"));
        assert_eq!(region_of("Івано-Франківська область"), Some("Івано-Франківська область"));
        assert_eq!(region_of("Mazovia"), None);
    }

    #[test]
    fn light_region_roundtrip() {
        assert_eq!(crate::cards::light::region_label("kyiv-region"), "Київська область");
        assert_eq!(crate::cards::light::region_slug("Київська область"), "kyiv-region");
        assert_eq!(crate::cards::light::region_slug("Чернігівська область"), "chernihiv");
        assert_eq!(crate::cards::light::region_slug("custom-slug"), "custom-slug");
    }

    #[test]
    fn coords_parsing() {
        assert_eq!(parse_coords("51.050224, 30.855243"), Some((51.050224, 30.855243)));
        assert_eq!(parse_coords("51.050224,30.855243"), Some((51.050224, 30.855243)));
        assert_eq!(parse_coords("51.050224 30.855243"), Some((51.050224, 30.855243)));
        assert_eq!(parse_coords("51,050224; 30,855243"), Some((51.050224, 30.855243)));
        assert_eq!(parse_coords("51,050224 30,855243"), Some((51.050224, 30.855243)));
        assert_eq!(parse_coords("-33.8688, 151.2093"), Some((-33.8688, 151.2093)));
        assert_eq!(parse_coords("95.0, 30.0"), None);
        assert_eq!(parse_coords("51.050224"), None);
        assert_eq!(parse_coords("51.05, 30.85, 10"), None);
    }

    #[test]
    fn geocoder_prefers_ua() {
        let j = json!({
            "results": [
                { "name": "Berezhok", "country_code": "RU", "latitude": 59.54, "longitude": 39.48 },
                { "name": "Бережок", "country_code": "UA", "latitude": 49.24, "longitude": 22.84 }
            ]
        });
        assert_eq!(pick_result(&j).and_then(|r| r["country_code"].as_str()), Some("UA"));
        let abroad = json!({ "results": [{ "name": "London", "country_code": "GB", "latitude": 51.5, "longitude": -0.12 }] });
        assert_eq!(pick_result(&abroad).and_then(|r| r["country_code"].as_str()), Some("GB"));
    }

    #[test]
    fn only_changed_fields_are_written() {
        let cfg = Cfg { v: json!({ "city": "Київ", "rates": ["USD"], "other": 1 }), path: "x".into(), broken: false };
        let start = read(&cfg);
        let mut c = cfg.v.clone();
        assert!(!apply(&mut c, &start, &start, None) && c == cfg.v);
        let mut end = start.clone();
        for x in end.iter_mut() {
            if x.0 == RATES {
                x.1 = "usd, eur xau".into();
            }
        }
        assert!(apply(&mut c, &start, &end, None));
        assert_eq!(c, json!({ "city": "Київ", "rates": ["USD", "EUR", "XAU"], "other": 1 }));
        // зміна самих координат пише lat/lon без зміни city
        let mut c2 = cfg.v.clone();
        assert!(apply(&mut c2, &start, &start, Some((51.050224, 30.855243))));
        assert_eq!(c2, json!({ "city": "Київ", "rates": ["USD"], "other": 1, "lat": 51.050224, "lon": 30.855243 }));
    }
}
