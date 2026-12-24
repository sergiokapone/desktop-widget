// Збережені розташування: іменовані знімки того, де стоїть віджет, які картки показано і в якому порядку (ключ layouts у config.json).
use serde_json::{Map, Value};
use std::sync::Mutex;
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Усе, що стосується розташування. Токени, міста, тема й решта налаштувань у знімок не входять і при виборі не міняються
const KEYS: [&str; 12] = ["layout", "layoutPos", "columns", "autoColumn", "width", "mirror", "monitor", "left", "right", "top", "placement", "show"];
/// сюди кладемо незбережене розташування перед переходом на інше, щоб його можна було повернути
pub const PREV: &str = "Попереднє (автоматично)";
pub const MAX: usize = 40;

fn snapshot(cfg: &Value) -> Map<String, Value> {
    KEYS.iter().filter_map(|k| cfg.get(*k).map(|v| (k.to_string(), v.clone()))).collect()
}

/// (назва, чи це поточне розташування)
pub fn list(cfg: &Value) -> Vec<(String, bool)> {
    let cur = snapshot(cfg);
    let all = cfg.get("layouts").and_then(|v| v.as_object());
    all.map_or(vec![], |o| o.iter().filter(|(_, v)| v.is_object()).take(MAX).map(|(n, v)| (n.clone(), v.as_object() == Some(&cur))).collect())
}

pub fn store(cfg: &mut Value, name: &str) {
    let s = snapshot(cfg);
    if !cfg.get("layouts").map_or(false, |v| v.is_object()) {
        cfg["layouts"] = Value::Object(Map::new());
    }
    cfg["layouts"][name] = Value::Object(s);
}

pub fn remove(cfg: &mut Value, name: &str) {
    if let Some(o) = cfg.get_mut("layouts").and_then(|v| v.as_object_mut()) {
        o.shift_remove(name);
    }
}

/// Переносить знімок у налаштування. Чого в знімку немає, того не було й тоді (діяло типове значення)
pub fn apply(cfg: &mut Value, name: &str) -> bool {
    let Some(s) = cfg.get("layouts").and_then(|l| l.get(name)).and_then(|v| v.as_object()).cloned() else { return false };
    if name != PREV && !list(cfg).iter().any(|(_, cur)| *cur) {
        store(cfg, PREV);
    }
    let Some(o) = cfg.as_object_mut() else { return false };
    for k in KEYS {
        match s.get(k) {
            Some(v) => {
                o.insert(k.into(), v.clone());
            }
            None => {
                o.shift_remove(k);
            }
        }
    }
    true
}

/// Вільна назва для нового розташування
pub fn free_name(cfg: &Value) -> String {
    let l = list(cfg);
    (1..).map(|i| format!("Розташування {i}")).find(|n| !l.iter().any(|(x, _)| x == n)).unwrap_or_default()
}

static TEXT: Mutex<String> = Mutex::new(String::new());

unsafe extern "system" fn dlg_proc(h: HWND, m: u32, w: WPARAM, _: LPARAM) -> isize {
    match m {
        WM_INITDIALOG => {
            let t = crate::shell::wide(&TEXT.lock().map(|t| t.clone()).unwrap_or_default());
            let _ = SetDlgItemTextW(h, 100, PCWSTR(t.as_ptr()));
            SendDlgItemMessageW(h, 100, 0x00C5, WPARAM(40), LPARAM(0)); // EM_LIMITTEXT
            let _ = SetForegroundWindow(h);
            1
        }
        WM_COMMAND if matches!(w.0 & 0xFFFF, 1 | 2) => {
            let ok = w.0 & 0xFFFF == 1;
            if ok {
                let mut b = [0u16; 64];
                let n = GetDlgItemTextW(h, 100, &mut b) as usize;
                if let Ok(mut t) = TEXT.lock() {
                    *t = String::from_utf16_lossy(&b[..n]).trim().to_string();
                }
            }
            let _ = EndDialog(h, ok as isize);
            1
        }
        _ => 0,
    }
}

/// Маленьке вікно з одним полем; None - скасовано або порожньо
pub fn ask_name(start: &str) -> Option<String> {
    // DLGTEMPLATE у пам'яті: слова по 16 біт, кожен елемент вирівняно на 4 байти
    fn d(t: &mut Vec<u16>, v: u32) {
        t.extend([v as u16, (v >> 16) as u16]);
    }
    fn s(t: &mut Vec<u16>, v: &str) {
        t.extend(crate::shell::wide(v));
    }
    let mut t: Vec<u16> = Vec::new();
    d(&mut t, WS_POPUP.0 | WS_CAPTION.0 | WS_SYSMENU.0 | (DS_MODALFRAME | DS_CENTER | DS_SETFONT) as u32);
    d(&mut t, WS_EX_TOPMOST.0);
    t.extend([4, 0, 0, 190, 62, 0, 0]); // елементів, x, y, ширина, висота, без меню, стандартний клас
    s(&mut t, "Зберегти розташування");
    t.push(9);
    s(&mut t, "Segoe UI");
    let vis = WS_CHILD.0 | WS_VISIBLE.0;
    let items: [(u32, [u16; 4], u16, u16, &str); 4] = [
        (vis, [8, 7, 174, 10], 200, 0x82, "Назва (наприклад: Робота, Дім):"),
        (vis | WS_BORDER.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32, [8, 19, 174, 13], 100, 0x81, ""),
        (vis | WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32, [78, 41, 50, 14], 1, 0x80, "Зберегти"),
        (vis | WS_TABSTOP.0, [132, 41, 50, 14], 2, 0x80, "Скасувати"),
    ];
    for (style, rect, id, class, text) in items {
        if t.len() % 2 == 1 {
            t.push(0);
        }
        d(&mut t, style);
        d(&mut t, 0);
        t.extend(rect);
        t.extend([id, 0xFFFF, class]);
        s(&mut t, text);
        t.push(0);
    }
    let buf: Vec<u32> = t.chunks(2).map(|c| c[0] as u32 | (c.get(1).copied().unwrap_or(0) as u32) << 16).collect();
    if let Ok(mut x) = TEXT.lock() {
        *x = start.to_string();
    }
    let r = unsafe {
        let hi = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).ok()?;
        DialogBoxIndirectParamW(Some(hi.into()), buf.as_ptr() as *const DLGTEMPLATE, None, Some(dlg_proc), LPARAM(0))
    };
    let name = TEXT.lock().ok()?.clone();
    (r == 1 && !name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn store_apply_and_keep_the_rest() {
        let mut c = json!({ "alertToken": "t", "top": 8, "show": { "clock": true } });
        store(&mut c, "A");
        assert_eq!(list(&c), [("A".to_string(), true)]);
        c["left"] = json!(500);
        c["show"]["clock"] = json!(false);
        c["alertToken"] = json!("new");
        assert!(!list(&c)[0].1);
        assert!(apply(&mut c, "A"));
        assert!(c.get("left").is_none() && c["show"]["clock"] == json!(true) && c["alertToken"] == json!("new"));
        // незбережене розташування не загубилось, і до нього можна повернутись
        assert!(apply(&mut c, PREV));
        assert!(c["left"] == json!(500) && c["show"]["clock"] == json!(false));
        assert!(!apply(&mut c, "немає"));
        remove(&mut c, "A");
        assert_eq!(list(&c), [(PREV.to_string(), true)]);
        assert_eq!(free_name(&c), "Розташування 1");
    }
}
