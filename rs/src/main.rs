// DesktopWidget (Rust): стовпчик карток на робочому столі. Кадр малюється в пам'яті й виставляється одним UpdateLayeredWindow
// (без перекомпонування WPF, тож нічого не смикається); дублікат на іншому моніторі - те саме зображення в другому вікні.
#![windows_subsystem = "windows"]

mod agenda;
mod card;
mod cards;
mod actions;
mod alarm;
mod cfg;
mod events;
mod gfx;
mod shell;
mod panel;
mod procview;
mod tips;
mod layouts;
mod update;

use card::*;
use chrono::{Local, Timelike};
use gfx::*;
use std::cell::RefCell;
use std::sync::mpsc::{channel, Receiver};
use std::time::Instant;
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub fn wake(h: isize) {
    unsafe {
        let _ = PostMessageW(Some(HWND(h as *mut core::ffi::c_void)), WM_APP, WPARAM(0), LPARAM(0));
    }
}

#[allow(dead_code)]
struct Placed {
    idx: usize,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    head_h: f32,
    content_w: f32,
    ch: Chrome,
    title: Option<String>,
    c_h: f32,
    left: bool,
}

/// Кількість колонок вертикального режиму: 0 = права, 1 = ліва, 2 = крайня ліва (зліва направо: NCOL-1 .. 0)
const NCOL: usize = 3;
const CFG_BAD: &str = "Файл не читається (зайва чи пропущена кома, лапки, дужка?). Виправте його - віджет перезапуститься сам. До того зміни з меню не зберігаються.";
/// імена колонок у placement (за номером)
const COL_NAMES: [&str; NCOL] = ["right", "left", "far"];

/// Тимчасовий підйом віджета над вікнами
struct Peek {
    born: Instant,
    last_active: Instant,
    fg: isize, // вікно, що було активним на момент підйому
}

/// Значок довідки «?»: номер для наведення й розмір
const HELP_HIT: i32 = 9102;
const HELP_D: f32 = 16.0;

#[allow(dead_code)]
struct Drag {
    cur0: POINT,
    pos0: (i32, i32),
    win: usize,
    moved: bool,
}

struct CDrag {
    idx: usize,
    moved: bool,
    drop: Option<(usize, bool)>, // картка-ціль, після неї?
}

#[derive(Clone, PartialEq)]
struct Mon {
    wa: RECT,
    name: String,
    primary: bool,
}

struct App {
    env: Env,
    cards: Vec<Box<dyn Card>>,
    order: Vec<(usize, u8)>, // (картка, номер колонки: 0 права, 1 ліва, 2 крайня ліва)
    spilled: Vec<usize>,     // картки, які автоматично перенесено в третю колонку (фіксуються, коли вмикається режим перетягування)
    ghost: bool,             // у режимі перетягування порожня колонка зліва як ціль скидання
    rx: Receiver<Msg>,
    cv: Cv,
    dpi: f32,
    fit: f32,
    wins: Vec<HWND>, // [0] - головне, далі дублікати
    mons: Vec<Mon>,
    main_mon: usize,
    mons_new: Option<Vec<Mon>>, // монітори змінились: чекаємо, поки новий набір повториться двічі поспіль
    dx: i32,
    anchor: (i32, i32), // позиція головного вікна (px)
    memdc: HDC,
    bmp: HBITMAP,
    bits: *mut u8,
    wpx: i32,
    hpx: i32,
    placed: Vec<Placed>,
    hover: Option<(usize, i32)>,
    inside: bool,                        // курсор над віджетом: показуємо панель кнопок
    refresh_until: Option<Instant>,
    sys_light: bool,                     // тема Windows (світла) - для theme: auto
    bar_open: bool,                      // панель розкрита (курсор біля верхнього краю)
    pending_menu: bool,                  // меню з кнопки «⋯» відкриваємо при відпусканні кнопки миші
    last_sec: u32,
    frames: u64,
    asleep: Vec<bool>,   // приховані картки, яким уже сказано sleep()
    base: Vec<u8>,       // готове тло карток (тіні, скло, рамки): найдорожча частина кадру, а змінюється рідко
    base_key: Vec<u32>,  // за яких розмірів і станів його намальовано
    part: Option<usize>, // наступний render() можна обмежити однією карткою (швидка анімація, напр. рівень мікрофона)
    born: Instant,
    top: bool,
    stamp: Option<std::time::SystemTime>,
    upd: Option<(String, String)>, // знайдене оновлення: (версія, url zip)
    upd_next: Option<Instant>,
    upd_job: Option<String>,            // версія, яка зараз завантажується
    upd_ready: Option<(String, String)>, // завантажена й перевірена: (версія, шлях до нового exe)
    upd_now: bool,                      // встановити, щойно завантажиться (попросив користувач), а не чекати спокою
    bye: bool,                          // нову копію вже запущено, ця завершується: другої не запускати
    upd_retry: Option<Instant>,         // після невдалого автооновлення: коли пробувати знову
    edit: bool,
    edit_until: Instant,
    drag: Option<Drag>,
    cdrag: Option<CDrag>,
    slider_drag: Option<(usize, i32, i32, f32, f32)>, // (картка, lo_id, hi_id, x0_px, x1_px)
    desk_up: bool,
    pinned: bool,
    panel_rc: Option<panel::Rc>,          // де зараз намальовано панель подробиць
    panel_gone: Option<(panel::Rc, Instant)>, // де вона щойно зникла: клік туди призначався панелі, а не картці під нею
    demo: Option<String>,                 // --hover=картка[?]: для знімків, вдає курсор на картці (? - на значку довідки)
    help_at: Option<(usize, bool, bool)>, // картка і кут значка «?»: (праворуч, унизу)
    card_hover: Option<(usize, Instant)>, // картка під курсором і з якого моменту (для значків дій)
    act_down: Option<(usize, i32)>,
    peek: Option<Peek>,                  // віджет тимчасово піднято кліком по іконці в треї
    peek_ended: Instant,
    flash: Option<(usize, Instant)>, // щойно перенесена з меню картка: коротка підсвітка, щоб око знайшло нове місце
    undo: Option<(String, String, Instant)>, // щойно схована картка: (ключ, назва, коли) - для «Скасувати»
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Підключені зараз монітори
fn monitors() -> Vec<Mon> {
    let mut v: Vec<Mon> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(mon_cb), LPARAM(&mut v as *mut _ as isize));
    }
    // перевірка без зміни справжніх моніторів (лише debug-збірка): DW_TEST_MONS = файл із рядками «назва x0 y0 x1 y1»
    #[cfg(debug_assertions)]
    if let Some(t) = std::env::var_os("DW_TEST_MONS").and_then(|f| std::fs::read_to_string(f).ok()) {
        v = t.lines().filter_map(|l| {
            let p: Vec<&str> = l.split_whitespace().collect();
            let n = |i: usize| p.get(i)?.parse::<i32>().ok();
            Some(Mon { wa: RECT { left: n(1)?, top: n(2)?, right: n(3)?, bottom: n(4)? }, name: p[0].into(), primary: v.is_empty() })
        }).collect();
        if let Some(m) = v.first_mut() {
            m.primary = true;
        }
    }
    v
}

/// Монітор із config.json; якщо його зараз немає - основний
fn pick_mon(mons: &[Mon], want: &str) -> usize {
    mons.iter().position(|m| m.name == want).or_else(|| mons.iter().position(|m| m.primary)).unwrap_or(0)
}

/// Лівий верхній кут за config.json: left/top від робочої області монітора, інакше right/top
fn start_anchor(cfg: &cfg::Cfg, wa: RECT, dpi: f32) -> (i32, i32) {
    let cw_px = ((cfg.width() + 8.0) * 2.0 * dpi) as i32;
    let top_px = (cfg.f("top", 8.0) as f32 * dpi) as i32;
    let x = match cfg.get("left") {
        Some(_) => wa.left + (cfg.f("left", 0.0) as f32 * dpi) as i32,
        None => wa.right - cw_px - (cfg.f("right", 14.0) as f32 * dpi) as i32,
    };
    (x, (wa.top + top_px).max(wa.top))
}

unsafe fn make_win() -> Option<HWND> {
    let hi = GetModuleHandleW(None).ok()?;
    CreateWindowExW(WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("DesktopWidgetRs"), w!("DesktopWidget"), WS_POPUP, 0, 0, 10, 10, None, None, Some(hi.into()), None).ok()
}

unsafe extern "system" fn mon_cb(hm: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> windows::core::BOOL {
    let v = &mut *(lp.0 as *mut Vec<Mon>);
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(hm, &mut mi as *mut _ as *mut MONITORINFO).as_bool() {
        let n = String::from_utf16_lossy(&mi.szDevice).trim_end_matches('\0').to_string();
        v.push(Mon { wa: mi.monitorInfo.rcWork, name: n, primary: mi.monitorInfo.dwFlags & 1 != 0 });
    }
    windows::core::BOOL(1)
}

impl App {
    fn visible(&self, i: usize) -> bool {
        let c = &self.cards[i];
        c.visible() && self.env.cfg.show(&c.key())
    }

    /// Розкладка двох колонок (логічні координати): повертає розміщення карток і розмір вікна
    fn layout(&mut self) -> (Vec<Placed>, f32, f32) {
        let cw = self.env.cfg.width();
        let col_w = cw + 8.0;
        let horiz = self.env.horiz;
        let mut cols: Vec<Vec<Placed>> = (0..NCOL).map(|_| Vec::new()).collect(); // за номером колонки: 0 = права, 1 = ліва, 2.. = лівіше
        self.cv.dry = true;
        self.ghost = false;
        self.cv.fill_h = 0.0;
        // порожня колонка посередині (напр. у «left» лише приховані картки, а «far» заповнена) блокувала і «Нову колонку», і автоперенос,
        // бо вони працюють лише коли порожня крайня. Тому колонки з видимими картками стискаємо до 0,1,2 без дірок
        if !horiz {
            let mut used: Vec<u8> = self.order.iter().filter(|(i, _)| self.visible(*i)).map(|(_, c)| *c).collect();
            used.sort_unstable();
            used.dedup();
            if used.iter().enumerate().any(|(n, c)| *c as usize != n) {
                for (_, c) in self.order.iter_mut() {
                    if let Some(n) = used.iter().position(|u| u == c) {
                        *c = n as u8;
                    }
                }
            }
        }
        let order = self.order.clone();
        for (idx, col) in order {
            if !self.visible(idx) {
                continue;
            }
            let ch = self.cards[idx].chrome();
            let title = self.cards[idx].title();
            let pad = ch.pad;
            let card_w = if horiz && self.cards[idx].wide(&self.env) { 2.0 * cw + 8.0 } else { cw };
            let content_w = card_w - 2.0 * ch.border - pad[0] - pad[2];
            self.cv.card = idx;
            let c_h = self.cards[idx].content(&mut self.cv, content_w, &self.env);
            let head_h = match &title {
                Some(_) => 16.0,
                None => 0.0,
            };
            let h = (c_h + head_h + pad[1] + pad[3] + 2.0 * ch.border).round();
            // у горизонтальному режимі лише два ряди: права колонка = верхній ряд, решта = нижній
            let slot = if horiz { (col as usize).min(1) } else { (col as usize).min(NCOL - 1) };
            cols[slot].push(Placed { idx, x: 0.0, y: 0.0, w: card_w, h, head_h, content_w, ch, title, c_h, left: col != 0 });
        }
        self.cv.dry = false;
        // замість стискання всього віджета: якщо колонки не влазять у висоту екрана, останні картки найвищої колонки переходять у третю (крайню ліву).
        // Лише коли користувач сам нічого не поклав у третю колонку; у режимі перетягування показуємо справжній порядок. Вимкнути: "autoColumn": false
        if !horiz && !self.edit && cols[NCOL - 1].is_empty() && self.env.cfg.b("autoColumn", true) {
            let m = &self.mons[self.main_mon];
            let avail = ((m.wa.bottom - self.anchor.1) as f32 - 14.0 * self.dpi) / self.dpi;
            let hh = |c: &Vec<Placed>| c.iter().map(|p| p.h + 6.0).sum::<f32>();
            let mut moved = false;
            self.spilled.clear();
            if avail > 300.0 {
                loop {
                    let (h0, h1) = (hh(&cols[0]), hh(&cols[1]));
                    let (src, hm) = if h1 >= h0 { (1, h1) } else { (0, h0) };
                    if hm <= avail || cols[src].len() <= 1 {
                        break;
                    }
                    let last_h = cols[src].last().map_or(0.0, |p| p.h + 6.0);
                    if hh(&cols[NCOL - 1]) + last_h > avail {
                        break;
                    }
                    if let Some(p) = cols[src].pop() {
                        self.spilled.push(p.idx);
                        cols[NCOL - 1].insert(0, p);
                    }
                    moved = true;
                }
                // вирівнювання: переносимо далі, поки це зменшує різницю між найвищою колонкою й третьою
                while moved {
                    let (h0, h1) = (hh(&cols[0]), hh(&cols[1]));
                    let (src, hm) = if h1 >= h0 { (1, h1) } else { (0, h0) };
                    let hf = hh(&cols[NCOL - 1]);
                    let last_h = cols[src].last().map_or(0.0, |p| p.h + 6.0);
                    if cols[src].len() <= 1 || hf + last_h >= hm - last_h {
                        break;
                    }
                    if let Some(p) = cols[src].pop() {
                        self.spilled.push(p.idx);
                        cols[NCOL - 1].insert(0, p);
                    }
                }
            }
        }
        if horiz {
            // два ряди (WrapPanel): основні картки зверху, додаткові знизу; ширина ряду в «одиницях» картки, широкі займають дві
            let units = |p: &Placed| if p.w > cw + 1.0 { 2 } else { 1 };
            let ncols = match self.env.cfg.i("columns", 0) {
                n if n > 0 => n as usize,
                _ => cols.iter().map(|r| r.iter().map(units).sum::<usize>()).max().unwrap_or(1).max(1),
            };
            let row_w = ncols as f32 * col_w;
            let mut y = 0.0;
            let mut all = Vec::new();
            for k in [0usize, 1usize] {
                let row = std::mem::take(&mut cols[k]);
                let mut line: Vec<Placed> = Vec::new();
                let mut x = 0.0;
                let flush = |line: &mut Vec<Placed>, y: &mut f32, all: &mut Vec<Placed>, end: f32| {
                    if line.is_empty() {
                        return;
                    }
                    // короткий ряд закінчується там само, де довгий: остання картка добирає ширини
                    if let Some(l) = line.last_mut() {
                        let missing = row_w - end;
                        if missing > 0.5 {
                            l.w += missing;
                            l.content_w += missing;
                        }
                    }
                    let lh = line.iter().fold(0.0f32, |a, p| a.max(p.h));
                    for mut p in line.drain(..) {
                        p.y = *y;
                        p.h = lh;
                        all.push(p);
                    }
                    *y += lh + 8.0;
                };
                for mut p in row {
                    let slot = units(&p) as f32 * col_w;
                    if x + slot > row_w + 0.5 && !line.is_empty() {
                        flush(&mut line, &mut y, &mut all, x);
                        x = 0.0;
                    }
                    p.x = x;
                    x += slot;
                    line.push(p);
                }
                flush(&mut line, &mut y, &mut all, x);
            }
            return (all, row_w, y.max(10.0));
        }
        // зліва направо: найбільший номер колонки першим; у режимі перетягування порожня крайня ліва колонка лишається місцем для скидання
        self.ghost = self.edit && cols[NCOL - 1].is_empty();
        let mut x = if self.ghost { col_w } else { 0.0 };
        let mut heights = vec![0.0f32; NCOL];
        let mut ncols = if self.ghost { 1 } else { 0 };
        for k in (0..NCOL).rev() {
            if cols[k].is_empty() {
                continue;
            }
            let mut y = 0.0;
            for p in cols[k].iter_mut() {
                p.x = x;
                p.y = y;
                y += p.h + 6.0;
            }
            heights[k] = y;
            x += col_w;
            ncols += 1;
        }
        // коротша колонка добирає висоти: її остання картка розтягується до низу
        let hmax = heights.iter().cloned().fold(0.0f32, f32::max);
        if ncols > 1 {
            for k in 0..NCOL {
                let d = hmax - heights[k];
                if cols[k].is_empty() || d <= 1.0 {
                    continue;
                }
                if d <= 60.0 {
                    // невелика різниця: добирає остання картка
                    if let Some(l) = cols[k].last_mut() {
                        l.h += d;
                    }
                } else {
                    // велика різниця: порівну між усіма картками колонки, щоб одна не ставала гігантською
                    let per = d / cols[k].len() as f32;
                    let mut y = 0.0;
                    for p in cols[k].iter_mut() {
                        p.h += per;
                        p.y = y;
                        y += p.h + 6.0;
                    }
                }
            }
        }
        let mut all = Vec::new();
        for c in cols {
            all.extend(c);
        }
        (all, ncols.max(1) as f32 * col_w, hmax.max(10.0))
    }

    fn win_pos(&self, i: usize, wpx: i32, hpx: i32) -> (i32, i32) {
        if i == 0 {
            return self.anchor;
        }
        let m = &self.mons[self.main_mon];
        let (relx, rely) = (self.anchor.0 - m.wa.left, self.anchor.1 - m.wa.top);
        let wa = self.mons.iter().enumerate().filter(|(j, _)| *j != self.main_mon).map(|(_, m)| m.wa).nth(i - 1).unwrap();
        ((wa.left + relx).clamp(wa.left, (wa.right - wpx).max(wa.left)), (wa.top + rely).clamp(wa.top, (wa.bottom - hpx).max(wa.top)))
    }

    fn ensure_surface(&mut self, wpx: i32, hpx: i32) {
        if wpx == self.wpx && hpx == self.hpx && !self.bits.is_null() {
            return;
        }
        // зміна розміру: прилипле до правого краю лишається прилиплим, і вікно не виходить за межі екрана по горизонталі.
        // Вертикально нічого не зсуваємо: від anchor.1 залежить доступна висота для масштабу, інакше масштаб "гойдається"
        {
            let wa = self.mons[self.main_mon].wa;
            let tol = (12.0 * self.dpi) as i32;
            if self.wpx > 0 && self.anchor.0 + self.wpx >= wa.right - tol {
                self.anchor.0 = wa.right - wpx;
            }
            self.anchor.0 = self.anchor.0.min(wa.right - wpx).max(wa.left);
            self.anchor.1 = self.anchor.1.max(wa.top);
        }
        unsafe {
            let screen = GetDC(None);
            let mut bi = BITMAPINFO::default();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = wpx;
            bi.bmiHeader.biHeight = -hpx;
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            bi.bmiHeader.biCompression = BI_RGB.0;
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(screen), &bi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            SelectObject(self.memdc, bmp.into());
            if !self.bmp.is_invalid() {
                let _ = DeleteObject(self.bmp.into());
            }
            ReleaseDC(None, screen);
            self.bmp = bmp;
            self.bits = bits as *mut u8;
        }
        self.wpx = wpx;
        self.hpx = hpx;
        self.cv.resize(wpx as u32, hpx as u32);
        for (i, hw) in self.wins.iter().enumerate() {
            let (x, y) = self.win_pos(i, wpx, hpx);
            unsafe {
                let _ = SetWindowPos(*hw, None, x, y, wpx, hpx, SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
    }

    fn light(&self) -> bool {
        match self.env.cfg.s("theme", "auto").to_lowercase().as_str() {
            "light" => true,
            "dark" => false,
            _ => self.sys_light,
        }
    }

    /// Чи можна зараз показувати накладки над карткою під курсором
    fn overlay_ok(&self) -> bool {
        !self.edit && !self.bar_open && self.cdrag.is_none() && self.drag.is_none() && self.slider_drag.is_none()
    }

    /// Куди поставити «?»: кут картки, який не зайнятий значками дій і де вміст найменше відрізняється від чистого тла.
    /// Викликати одразу після малювання карток, до накладок; вибір тримається, поки курсор на картці
    fn pick_help(&mut self) {
        let Some((idx, _)) = self.card_hover.filter(|_| self.env.cfg.b("cardHelp", true)) else {
            self.help_at = None;
            return;
        };
        if self.help_at.map_or(false, |h| h.0 == idx) {
            return;
        }
        self.help_at = None;
        let Some(p) = self.placed.iter().find(|p| p.idx == idx) else { return };
        let key = self.cards[idx].key();
        if tips::for_card(&key, &self.env).is_none() {
            return;
        }
        let act = !actions::for_card(&key, &self.env).is_empty();
        let hide = self.env.cfg.b("cardActions", true);
        let (ab, hb) = (actions::bottom_anchor(&key), actions::hide_bottom(&key));
        let (d, m) = (HELP_D, 5.0);
        let (l, r, t, b) = (p.x + m, p.x + p.w - m - d, p.y + m, p.y + p.h - m - d);
        // (праворуч, унизу, зайнято): ліворуч унизу, праворуч унизу, ліворуч угорі, праворуч угорі (там ще й панель кнопок віджета)
        let all = [(false, true, false), (true, true, (act && ab) || (hide && hb)), (false, false, hide && !hb), (true, false, (act && !ab) || p.y < 30.0)];
        let (s, wpx) = (self.cv.s, self.cv.pm.width() as usize);
        let (cur, base) = (self.cv.pm.data(), &self.base);
        let mut best: Option<(usize, bool, bool)> = None;
        for (right, low, _) in all.iter().filter(|c| !c.2) {
            let (x, y) = (if *right { r } else { l }, if *low { b } else { t });
            let (x0, x1) = ((x * s).max(0.0) as usize, (((x + d) * s) as usize).min(wpx));
            let mut diff = 0;
            for row in (y * s).max(0.0) as usize..((y + d) * s) as usize {
                let (a, b) = ((row * wpx + x0) * 4, (row * wpx + x1) * 4);
                if a < b && b <= cur.len() && b <= base.len() {
                    diff += cur[a..b].chunks_exact(4).zip(base[a..b].chunks_exact(4)).filter(|(p, q)| p != q).count();
                }
            }
            if best.map_or(true, |b| diff < b.0) {
                best = Some((diff, *right, *low));
            }
        }
        self.help_at = best.map(|(_, right, low)| (idx, right, low));
    }

    /// Значок «?» у вільному куті картки; сама довідка відкривається в панелі, поки курсор на ньому
    fn draw_help(&mut self, light: bool) {
        let (Some((idx, t0)), Some((h, right, low))) = (self.card_hover, self.help_at) else { return };
        let Some(p) = self.placed.iter().find(|p| p.idx == idx) else { return };
        let (x, y) = (if right { p.x + p.w - 5.0 - HELP_D } else { p.x + 5.0 }, if low { p.y + p.h - 5.0 - HELP_D } else { p.y + 5.0 });
        let a = ((t0.elapsed().as_millis() as f32 - self.env.cfg.i("actionDelayMs", 350) as f32) / 150.0).clamp(0.0, 1.0);
        if h != idx || a <= 0.0 || !self.overlay_ok() {
            return;
        }
        let peek_new = self.peek.as_ref().map_or(false, |p| p.born.elapsed().as_millis() < 300);
        self.cv.ox = 0.0;
        self.cv.oy = 0.0;
        self.cv.card = idx;
        self.cv.light = false;
        let hov = self.cv.hov(HELP_HIT);
        let fade = |c: &str| -> Col {
            let mut c = hex(c);
            c[3] = (c[3] as f32 * a * if hov { 1.0 } else { 0.7 }).round() as u8;
            c
        };
        let (bg, fg, ring) = if light { ("#F2FFFFFF", if hov { "#0F1A24" } else { "#5B6B7B" }, "#40000000") } else { ("#E6101923", if hov { "#FFFFFF" } else { "#B8C7D6" }, "#50FFFFFF") };
        let r = HELP_D / 2.0;
        self.cv.circle(x + r, y + r, r, fade(bg));
        self.cv.circle_line(x + r, y + r, r - 0.5, fade(ring), 1.0);
        let t = T::new(10.0).semi().rgb(fade(fg)).center();
        let th = self.cv.line_h(&t);
        self.cv.text(&t, "?", x, y + (HELP_D - th) / 2.0, HELP_D);
        if a >= 0.6 && !peek_new {
            self.cv.hit(x - 2.0, y - 2.0, HELP_D + 4.0, HELP_D + 4.0, HELP_HIT);
        }
        self.cv.card = 0;
    }

    /// Панель поверх віджета поруч із карткою: подробиці (розклад світла, графіки курсів, погода по годинах),
    /// а поки курсор на «?» - довідка. Зникає, щойно курсор залишає картку
    fn draw_panel(&mut self, light: bool) {
        self.panel_rc = None;
        let Some((idx, t0)) = self.card_hover else { return };
        if !self.overlay_ok() || self.undo.is_some() {
            return;
        }
        let help = self.hover == Some((idx, HELP_HIT));
        let a = if help { 1.0 } else { ((t0.elapsed().as_millis() as f32 - self.env.cfg.i("detailsDelayMs", 600) as f32) / 150.0).clamp(0.0, 1.0) };
        if a <= 0.0 || (!help && !self.env.cfg.b("cardDetails", true)) {
            return;
        }
        let Some(card) = self.placed.iter().find(|p| p.idx == idx).map(|p| (p.x, p.y, p.w, p.h)) else { return };
        let (lw, lh) = (self.wpx as f32 / self.cv.s, self.hpx as f32 / self.cv.s);
        let twin = !help && self.cards[idx].details_twin();
        let pad = if twin { 0.0f32 } else { 10.0 };
        let tt = T::new(10.0).wrap().c("#DDE7F0");
        let txt = if help { tips::for_card(&self.cards[idx].key(), &self.env) } else { None };
        let maxw = (lw - 6.0).min(if help { 250.0 } else if self.env.horiz { 480.0 } else { 304.0 });
        let (iw, ih) = match &txt {
            Some(t) => self.cv.measure(&tt, t, maxw - 2.0 * pad),
            None if twin => (card.2, card.3 + 2.0),
            None => {
                self.cv.dry = true;
                let h = self.cards[idx].details(&mut self.cv, maxw - 2.0 * pad, &self.env);
                self.cv.dry = false;
                (maxw - 2.0 * pad, h)
            }
        };
        if ih <= 0.0 {
            return;
        }
        let (bw, bh) = (iw + 2.0 * pad, ih + 2.0 * pad - 2.0);
        let (x, y) = if twin { panel::twin(card, (lw, lh)) } else { panel::place(card, (bw, bh), (lw, lh)) };
        // поява: змішуємо готову панель із тим, що було під нею
        let under = if a < 1.0 { Some(self.cv.pm.data().to_vec()) } else { None };
        self.cv.ox = 0.0;
        self.cv.oy = 0.0;
        self.cv.card = usize::MAX;
        self.cv.light = false;
        self.panel_rc = Some((x, y, bw, bh));
        // рамка картки, до якої належить панель
        self.cv.rect_line(card.0, card.1, card.2, card.3, 10.0, hex(if light { "#991767C2" } else { "#8C7CC4FF" }), 1.5);
        if !twin {
            self.cv.rect(x, y, bw, bh, 9.0, hex(if light { "#FAFFFFFF" } else { "#F7101923" }));
            self.cv.rect_line(x, y, bw, bh, 9.0, hex(if light { "#38000000" } else { "#48FFFFFF" }), 1.0);
        }
        self.cv.light = light && !twin; // картка дати має власні кольори в обох темах
        self.cv.ox = x + pad;
        self.cv.oy = if twin { y } else { y + pad - 2.0 };
        match &txt {
            Some(t) => {
                self.cv.text(&tt, t, 0.0, 0.0, iw + 0.5);
            }
            None => {
                self.cv.fill_h = if twin { bh } else { 0.0 };
                self.cards[idx].details(&mut self.cv, iw, &self.env);
                self.cv.fill_h = 0.0;
            }
        }
        if let Some(u) = under {
            for (d, s) in self.cv.pm.data_mut().iter_mut().zip(u) {
                if *d != s {
                    *d = (s as f32 + (*d as f32 - s as f32) * a).round() as u8;
                }
            }
        }
        self.cv.light = false;
        self.cv.ox = 0.0;
        self.cv.oy = 0.0;
        self.cv.card = 0;
    }

    /// Значки дій у куті картки під курсором: з'являються із затримкою, плавно; нічого не зсувають
    fn draw_actions(&mut self, light: bool) {
        let Some((idx, t0)) = self.card_hover else { return };
        if !self.env.cfg.b("cardActions", true) || self.edit || self.bar_open || self.cdrag.is_some() || self.drag.is_some() {
            return;
        }
        let delay = self.env.cfg.i("actionDelayMs", 350) as f32;
        let a = ((t0.elapsed().as_millis() as f32 - delay) / 150.0).clamp(0.0, 1.0);
        if a <= 0.0 {
            return;
        }
        let Some(p) = self.placed.iter().find(|p| p.idx == idx) else { return };
        let (px, py, pw, ph) = (p.x, p.y, p.w, p.h);
        let key = self.cards[idx].key();
        let acts = actions::for_card(&key, &self.env);
        let can_hide = (0..self.cards.len()).filter(|i| self.visible(*i)).count() > 1;
        if acts.is_empty() && !can_hide {
            return;
        }
        let sc = self.cv.s;
        let lw = self.wpx as f32 / sc;
        let bottom = actions::bottom_anchor(&key);
        self.cv.ox = 0.0;
        self.cv.oy = 0.0;
        self.cv.card = idx;
        self.cv.light = false;
        let peek_new = self.peek.as_ref().map_or(false, |p| p.born.elapsed().as_millis() < 300);
        let (d, r) = (18.0f32, 9.0f32);
        let y = if bottom { py + ph - 5.0 - d } else { py + 5.0 };
        let fade = |c: Col, k: f32| -> Col {
            let mut c = c;
            c[3] = (c[3] as f32 * k * a).round() as u8;
            c
        };
        for (k, ac) in acts.iter().enumerate() {
            let x = px + pw - 5.0 - d - k as f32 * (d + 3.0);
            let id = 9000 + k as i32;
            let hov = self.cv.hov(id);
            let (bg, fg, ring) = match (light, hov) {
                (false, false) => ("#B0101923", "#B8C7D6", "#30FFFFFF"),
                (false, true) => ("#E6101923", "#FFFFFF", "#60FFFFFF"),
                (true, false) => ("#CCFFFFFF", "#5B6B7B", "#26000000"),
                (true, true) => ("#F2FFFFFF", "#0F1A24", "#50000000"),
            };
            let k_op: f32 = if hov { 1.0 } else { 0.55 };
            self.cv.circle(x + r, y + r, r, fade(hex(bg), k_op.max(0.55)));
            self.cv.circle_line(x + r, y + r, r - 0.5, fade(hex(ring), k_op), 1.0);
            let t = T::new(10.5).mdl().rgb(fade(hex(fg), 1.0)).center();
            let th = self.cv.line_h(&t);
            self.cv.text(&t, ac.glyph, x, y + (d - th) / 2.0, d);
            if a >= 0.6 && !peek_new {
                self.cv.hit(x - 2.0, y - 2.0, d + 4.0, d + 4.0, id);
            }
            if hov {
                let tt = T::new(10.0).c(if light { "#1B2733" } else { "#DDE7F0" });
                let tw = self.cv.width(&tt, &ac.tip) + 14.0;
                let tx = (x + r - tw / 2.0).clamp(2.0, (lw - tw - 2.0).max(2.0));
                let ty = if bottom { y - 24.0 } else { y + d + 5.0 };
                self.cv.rect(tx, ty, tw, 20.0, 6.0, hex(if light { "#F2FFFFFF" } else { "#F0101923" }));
                self.cv.rect_line(tx, ty, tw, 20.0, 6.0, hex(if light { "#30000000" } else { "#40FFFFFF" }), 1.0);
                self.cv.text(&tt, &ac.tip, tx + 7.0, ty + (20.0 - self.cv.line_h(&tt)) / 2.0, tw);
            }
        }
        // «×»: сховати картку (повернути можна кнопкою «Скасувати» або в меню); у лівому верхньому куті, а де там стрілка - унизу праворуч
        if can_hide {
            let hd = 16.0f32;
            let low = actions::hide_bottom(&key);
            let (hx, hy) = if low { (px + pw - 5.0 - hd - acts.len() as f32 * (d + 3.0), py + ph - 6.0 - hd) } else { (px + 5.0, py + 5.0) };
            let hov = self.cv.hov(9100);
            if hov || low {
                self.cv.circle(hx + hd / 2.0, hy + hd / 2.0, hd / 2.0, fade(hex(if light { "#F2FFFFFF" } else { "#E6101923" }), 1.0));
            }
            let col = match (light, hov) {
                (false, false) => "#8CB8C7D6",
                (false, true) => "#FF6B6B",
                (true, false) => "#8C5B6B7B",
                (true, true) => "#C62828",
            };
            let t = T::new(9.5).mdl().rgb(fade(hex(col), 1.0)).center();
            let th = self.cv.line_h(&t);
            self.cv.text(&t, "\u{E711}", hx, hy + (hd - th) / 2.0, hd);
            if a >= 0.6 && !peek_new {
                self.cv.hit(hx - 2.0, hy - 2.0, hd + 4.0, hd + 4.0, 9100);
            }
            if hov {
                let tt = T::new(10.0).c(if light { "#1B2733" } else { "#DDE7F0" });
                let tip = "Сховати картку";
                let tw = self.cv.width(&tt, tip) + 14.0;
                let tx = hx.clamp(2.0, (lw - tw - 2.0).max(2.0));
                let ty = if low { hy - 25.0 } else { hy + hd + 5.0 };
                self.cv.rect(tx, ty, tw, 20.0, 6.0, hex(if light { "#F2FFFFFF" } else { "#F0101923" }));
                self.cv.rect_line(tx, ty, tw, 20.0, 6.0, hex(if light { "#30000000" } else { "#40FFFFFF" }), 1.0);
                self.cv.text(&tt, tip, tx + 7.0, ty + (20.0 - self.cv.line_h(&tt)) / 2.0, tw);
            }
        }
        self.cv.card = 0;
    }

    /// Плашка «Сховано: … · Скасувати» знизу по центру на 6 секунд
    fn draw_undo(&mut self, light: bool) {
        let Some((_, name, t0)) = self.undo.clone() else { return };
        if t0.elapsed().as_secs() >= 6 {
            return;
        }
        let sc = self.cv.s;
        let (lw, lh) = (self.wpx as f32 / sc, self.hpx as f32 / sc);
        let tt = T::new(10.5).c(if light { "#1B2733" } else { "#DDE7F0" });
        let bt = T::new(10.5).semi().c(if light { "#1767C2" } else { "#7CC4FF" });
        let label = format!("Сховано: {name}");
        let (lwid, bwid) = (self.cv.width(&tt, &label), self.cv.width(&bt, "Скасувати"));
        let pw = lwid + bwid + 38.0;
        let (px, py) = (((lw - pw) / 2.0).max(2.0), (lh - 34.0).max(2.0));
        self.cv.ox = 0.0;
        self.cv.oy = 0.0;
        self.cv.card = usize::MAX;
        self.cv.light = false;
        self.cv.rect(px, py, pw, 26.0, 13.0, hex(if light { "#F5FFFFFF" } else { "#F0101923" }));
        self.cv.rect_line(px, py, pw, 26.0, 13.0, hex(if light { "#30000000" } else { "#40FFFFFF" }), 1.0);
        self.cv.text(&tt, &label, px + 14.0, py + (26.0 - self.cv.line_h(&tt)) / 2.0, lwid + 2.0);
        let bx = px + 14.0 + lwid + 10.0;
        let hov = self.cv.hov(9101);
        if hov {
            self.cv.rect(bx - 5.0, py + 3.0, bwid + 10.0, 20.0, 10.0, hex(if light { "#1A000000" } else { "#22FFFFFF" }));
        }
        self.cv.text(&bt, "Скасувати", bx, py + (26.0 - self.cv.line_h(&bt)) / 2.0, bwid + 2.0);
        self.cv.hit(bx - 5.0, py + 3.0, bwid + 10.0, 20.0, 9101);
        self.cv.card = 0;
    }

    fn render(&mut self) {
        let (placed, wl, hl) = self.layout();
        // масштаб: DPI системи і підгонка під висоту екрана (кроками по 2 %, без дрібних стрибків)
        let m = &self.mons[self.main_mon];
        let avail = (m.wa.bottom - self.anchor.1) as f32 - 14.0 * self.dpi;
        let need = hl * self.dpi;
        let ideal = if need > avail && avail > 300.0 && !self.env.horiz { avail / need } else { 1.0 };
        let cand = if ideal >= 1.0 { 1.0 } else { (ideal * 50.0).floor() / 50.0 };
        if !(self.fit <= ideal + 0.0005 && (cand - self.fit) < 0.04) {
            if (self.fit - cand).abs() > 0.001 {
                self.env.log(&format!("fit {:.2} -> {:.2} (ideal {:.2}, need {:.0}, avail {:.0}, top {})", self.fit, cand, ideal, need, avail, self.anchor.1));
            }
            self.fit = cand;
        }
        let s = self.dpi * self.fit;
        let (wpx, hpx) = ((wl * s).ceil() as i32, (hl * s).ceil() as i32);
        self.ensure_surface(wpx, hpx);
        self.cv.s = s;
        self.cv.hover = self.hover;
        let light = self.light();
        // cardShadow: "off" | "light" (типово) | "normal" - м'яка тінь із шарів зі зростаючим розсіюванням
        let (shadow_n, shadow_a): (i32, u8) = match self.env.cfg.s("cardShadow", "light").to_lowercase().as_str() {
            "off" | "false" | "none" => (0, 0),
            "normal" | "strong" => (7, if light { 9 } else { 14 }),
            _ => (6, if light { 5 } else { 8 }),
        };
        let (ml, mt, mr, mb) = if shadow_n > 0 {
            let emax = (shadow_n - 1) as f32 * 0.9;
            (emax + 1.0, (0.4 * emax - 1.5).max(0.0) + 1.0, emax + 1.0, 1.5 + 1.6 * emax + 1.0)
        } else {
            (1.0, 1.0, 1.0, 1.0)
        };
        let ga = self.env.cfg.i("glassAlpha", 200).clamp(60, 255) as u8;
        let mut key: Vec<u32> = vec![wpx as u32, hpx as u32, s.to_bits(), light as u32, self.edit as u32, shadow_n as u32, shadow_a as u32, ga as u32];
        for p in placed.iter().filter(|p| !p.ch.plain) {
            key.extend([p.x, p.y, p.w, p.h, p.ch.border].map(f32::to_bits));
            key.extend([self.cards[p.idx].warn() as u32, p.ch.bg.is_some() as u32, u32::from_le_bytes(p.ch.bg.unwrap_or([0; 4]))]);
        }
        let same_base = key == self.base_key && self.base.len() == self.cv.pm.data().len();
        let part = self.part.take().filter(|&pi| same_base && self.can_partial(pi, &placed, wpx, hpx, s));
        let mut dirty_rect: Option<(i32, i32, i32, i32)> = None;
        let mut redraw: Vec<usize> = Vec::new();
        let mut redraw_content: Vec<usize> = Vec::new();
        if let Some(pi) = part {
            // частковий кадр: повертаємо чисте тло в прямокутнику картки разом з її тінню й перемальовуємо її та сусідів, чия тінь чи край
            // потрапили в цей прямокутник; усе малювання (вектори й текст) обрізається точно по пікселях цього прямокутника
            if let Some(p) = placed.iter().find(|p| p.idx == pi) {
                let x0 = (((p.x - ml) * s).floor().max(0.0)) as i32;
                let y0 = (((p.y - mt) * s).floor().max(0.0)) as i32;
                let x1 = (((p.x + p.w + mr) * s).ceil().min(wpx as f32)) as i32;
                let y1 = (((p.y + p.h + mb) * s).ceil().min(hpx as f32)) as i32;
                let stride = wpx as usize * 4;
                let data = self.cv.pm.data_mut();
                for row in y0..y1 {
                    let o = row as usize * stride;
                    let r = o + x0 as usize * 4..o + x1 as usize * 4;
                    data[r.clone()].copy_from_slice(&self.base[r]);
                }
                let (rx0, ry0, rx1, ry1) = (x0 as f32 / s, y0 as f32 / s, x1 as f32 / s, y1 as f32 / s);
                redraw = placed
                    .iter()
                    .filter(|q| q.x - ml < rx1 && q.x + q.w + mr > rx0 && q.y - mt < ry1 && q.y + q.h + mb > ry0)
                    .map(|q| q.idx)
                    .collect();
                redraw_content = placed
                    .iter()
                    .filter(|q| {
                        q.idx == pi
                            || (q.x + q.ch.border + q.ch.pad[0] < rx1
                                && q.x + q.w - q.ch.border - q.ch.pad[2] > rx0
                                && q.y + q.ch.border + q.ch.pad[1] < ry1
                                && q.y + q.h - q.ch.border - q.ch.pad[3] > ry0)
                    })
                    .map(|q| q.idx)
                    .collect();
                self.cv.hits.retain(|h| !redraw_content.contains(&h.card));
                self.cv.set_clip_px(x0, y0, x1, y1);
                dirty_rect = Some((x0, y0, x1, y1));
            }
        } else {
            self.cv.clear();
            if same_base {
                self.cv.pm.data_mut().copy_from_slice(&self.base);
            } else {
                self.draw_base(&placed, light, ga, shadow_n, shadow_a);
                self.base.clear();
                self.base.extend_from_slice(self.cv.pm.data());
                self.base_key = key;
            }
        }
        if self.ghost {
            // порожня крайня ліва колонка: ціль для скидання картки
            let hot = matches!(self.cdrag.as_ref().and_then(|c| c.drop), Some((usize::MAX, _)));
            let gw = self.env.cfg.width();
            self.cv.ox = 0.0;
            self.cv.oy = 0.0;
            self.cv.card = usize::MAX;
            self.cv.light = false;
            self.cv.rect(0.0, 0.0, gw, hl, 10.0, hex(if hot { "#3347A8FF" } else { "#1247A8FF" }));
            self.cv.rect_line(0.0, 0.0, gw, hl, 10.0, hex(if hot { "#9AD0FF" } else { "#6647A8FF" }), if hot { 2.0 } else { 1.0 });
            let gt = T::new(10.5).semi().c("#9AD0FF").center().wrap();
            let (_, th) = self.cv.measure(&gt, "Нова колонка: перетягніть картку сюди", gw - 24.0);
            self.cv.text(&gt, "Нова колонка: перетягніть картку сюди", 12.0, (hl - th) / 2.0, gw - 24.0);
        }
        for p in &placed {
            if part.is_some() && !redraw.contains(&p.idx) {
                continue;
            }
            if !p.ch.plain {
                self.cv.light = false;
                self.cv.ox = 0.0;
                self.cv.oy = 0.0;
                if let Some(k) = self.cards[p.idx].pulse().filter(|_| !self.edit) {
                    // м'яке «дихання» бурштином: світло скоро вимкнуть
                    let fade = |a: f32| -> Col {
                        let mut c = hex(WARN);
                        c[3] = (a * k.clamp(0.0, 1.0)).round() as u8;
                        c
                    };
                    self.cv.rect(p.x, p.y, p.w, p.h, 10.0, fade(34.0));
                    self.cv.rect_line(p.x, p.y, p.w, p.h, 10.0, fade(200.0), 2.0);
                }
            }
            if part.is_some() && !redraw_content.contains(&p.idx) {
                continue;
            }
            let (cx, cy) = (p.x + p.ch.border + p.ch.pad[0], p.y + p.ch.border + p.ch.pad[1]);
            self.cv.light = light && self.cards[p.idx].themed();
            if let Some(t) = &p.title {
                self.cv.ox = cx;
                self.cv.oy = cy;
                self.cv.text(&T::new(9.5).semi().c("#9DB2C5").trim(), t, 0.0, 0.0, p.content_w);
            }
            let inner = p.h - 2.0 * p.ch.border - p.ch.pad[1] - p.ch.pad[3] - p.head_h;
            let off = if self.cards[p.idx].vcenter() { ((inner - p.c_h) / 2.0).max(0.0) } else { 0.0 };
            self.cv.fill_h = inner;
            self.cv.ox = cx;
            self.cv.oy = cy + p.head_h + off;
            self.cv.card = p.idx;
            self.cards[p.idx].content(&mut self.cv, p.content_w, &self.env);
        }
        self.cv.light = false;
        if let Some((fi, t0)) = self.flash {
            let e = t0.elapsed().as_millis() as f32;
            if e < 1500.0 {
                if let Some(p) = placed.iter().find(|p| p.idx == fi) {
                    // два м'яких удари: картка «пульсує» акцентом і згасає
                    let k = (1.0 - e / 1500.0) * (0.65 + 0.35 * (e / 120.0).cos());
                    let a = (k.clamp(0.0, 1.0) * 255.0) as u8;
                    self.cv.ox = 0.0;
                    self.cv.oy = 0.0;
                    self.cv.rect(p.x, p.y, p.w, p.h, 10.0, hex(&format!("#{:02X}47A8FF", a / 4)));
                    self.cv.rect_line(p.x, p.y, p.w, p.h, 10.0, hex(&format!("#{:02X}9AD0FF", a)), 2.5);
                }
            }
        }
        if let Some(cd) = &self.cdrag {
            if let Some((t, after)) = cd.drop {
                if let Some(p) = placed.iter().find(|p| p.idx == t) {
                    self.cv.ox = 0.0;
                    self.cv.oy = 0.0;
                    // мітка посередині проміжку між картками (6 px по вертикалі, 8 по горизонталі): м'яке сяйво, лінія й круглі кінці
                    let (glow, core, dot) = (hex("#4047A8FF"), hex("#47A8FF"), hex("#CFE6FF"));
                    if self.env.horiz {
                        let x = (if after { p.x + p.w + 4.0 } else { p.x - 4.0 }).max(2.0);
                        let (y0, y1) = (p.y + 4.0, p.y + p.h - 4.0);
                        self.cv.rect(x - 4.0, y0, 8.0, y1 - y0, 4.0, glow);
                        self.cv.rect(x - 2.0, y0, 4.0, y1 - y0, 2.0, core);
                        self.cv.circle(x, y0, 3.5, dot);
                        self.cv.circle(x, y1, 3.5, dot);
                    } else {
                        let y = (if after { p.y + p.h + 3.0 } else { p.y - 3.0 }).max(2.0);
                        let (x0, x1) = (p.x + 6.0, p.x + p.w - 6.0);
                        self.cv.rect(x0, y - 4.0, x1 - x0, 8.0, 4.0, glow);
                        self.cv.rect(x0, y - 2.0, x1 - x0, 4.0, 2.0, core);
                        self.cv.circle(x0, y, 3.5, dot);
                        self.cv.circle(x1, y, 3.5, dot);
                    }
                }
            }
        }
        self.cv.clear_clip();
        if part.is_none() && self.peek.is_some() {
            // тонка рамка: віджет піднято тимчасово
            self.cv.ox = 0.0;
            self.cv.oy = 0.0;
            self.cv.card = usize::MAX;
            // по краях карток, а не вікна: у вікні праворуч і знизу є ще проміжок після останньої картки, і рамка виходила зсунутою
            let (fw, fh) = placed.iter().fold((0.0f32, 0.0f32), |m, p| (m.0.max(p.x + p.w), m.1.max(p.y + p.h)));
            self.cv.rect_line(0.0, 0.0, fw, fh, 10.0, hex(if light { "#661767C2" } else { "#5547A8FF" }), 1.5);
            self.cv.card = 0;
        }
        if part.is_none() {
            self.pick_help();
            self.draw_panel(light);
            self.draw_help(light);
            self.draw_actions(light);
            self.draw_undo(light);
        }
        // панель кнопок: у спокої лише тонка «ручка» по верхньому краю; розкривається, коли курсор біля верхнього краю справа
        if part.is_none() && self.inside && self.env.cfg.b("hoverBar", true) && self.cdrag.is_none() && self.drag.is_none() {
            let sc = self.cv.s;
            let lw = self.wpx as f32 / sc;
            let (bw, n) = (20.0f32, 3);
            let pw = bw * n as f32 + 2.0 * (n as f32 - 1.0) + 8.0;
            let (px, py) = (lw - pw - 6.0, 3.0);
            self.cv.ox = 0.0;
            self.cv.oy = 0.0;
            self.cv.card = usize::MAX;
            if !self.bar_open {
                self.cv.rect(px + pw / 2.0 - 14.0, 2.0, 28.0, 4.0, 2.0, hex(if self.upd.is_some() { "#99FFB020" } else { "#55FFFFFF" }));
            } else {
                self.cv.rect(px, py, pw, 24.0, 12.0, hex("#EB0E1620"));
                self.cv.rect_line(px, py, pw, 24.0, 12.0, hex("#50FFFFFF"), 1.0);
                let spin = self.refresh_until.map_or(false, |t| Instant::now() < t);
                let items: [(&str, &str, bool); 3] = [("\u{E72C}", "Оновити все", spin), ("\u{E70F}", "Перетягувати картки", self.edit), ("\u{E712}", "Меню", false)];
                for (i, (g, tip, on)) in items.iter().enumerate() {
                    let bx = px + 4.0 + i as f32 * (bw + 2.0);
                    let id = i as i32 + 1;
                    let hov = self.cv.hov(id);
                    if hov || *on {
                        self.cv.circle(bx + bw / 2.0, py + 12.0, 10.0, hex(if *on { "#5047A8FF" } else { "#38FFFFFF" }));
                    }
                    let t = T::new(12.0).mdl().c(if *on { "#9AD0FF" } else if hov { "#FFFFFF" } else { "#B8C7D6" }).center();
                    let th = self.cv.line_h(&t);
                    self.cv.text(&t, g, bx, py + (24.0 - th) / 2.0, bw);
                    self.cv.hit(bx, py + 2.0, bw, 20.0, id);
                    if id == 3 && self.upd.is_some() {
                        self.cv.circle(bx + bw - 4.0, py + 5.0, 3.5, hex("#FFFFB020"));
                    }
                    if hov {
                        let tt = T::new(10.0).c("#DDE7F0");
                        let tip = &if id == 3 && self.upd.is_some() { format!("{tip} · є оновлення") } else { tip.to_string() };
                        let tw = self.cv.width(&tt, tip) + 14.0;
                        let tx = (bx + bw / 2.0 - tw / 2.0).clamp(2.0, lw - tw - 2.0);
                        self.cv.rect(tx, py + 29.0, tw, 20.0, 6.0, hex("#F0101923"));
                        self.cv.rect_line(tx, py + 29.0, tw, 20.0, 6.0, hex("#40FFFFFF"), 1.0);
                        self.cv.text(&tt, tip, tx + 7.0, py + 29.0 + (20.0 - self.cv.line_h(&tt)) / 2.0, tw);
                    }
                }
            }
            self.cv.card = 0;
        }
        self.placed = placed;
        unsafe { self.present(dirty_rect) };
    }

    /// тло карток: тінь, скло, рамка стану, вигляд у режимі перетягування
    fn draw_base(&mut self, placed: &[Placed], light: bool, ga: u8, shadow_n: i32, shadow_a: u8) {
        for p in placed {
            let warn = self.cards[p.idx].warn();
            if !p.ch.plain {
                self.cv.light = false;
                let bg = match (p.ch.bg, light) {
                    (Some(c), false) => c,
                    // власний фон (тривога) у світлій темі: пастельний відтінок того ж кольору
                    (Some(c), true) => [(255.0 - (255.0 - c[0] as f32) * 0.22) as u8, (255.0 - (255.0 - c[1] as f32) * 0.22) as u8, (255.0 - (255.0 - c[2] as f32) * 0.22) as u8, 0xE0],
                    (None, false) => {
                        let mut c = hex("#121C27");
                        c[3] = ga;
                        c
                    }
                    (None, true) => {
                        let mut c = hex("#F6F8FB");
                        c[3] = ga.max(0xE6);
                        c
                    }
                };
                self.cv.ox = 0.0;
                self.cv.oy = 0.0;
                // глибина: м'яка тінь знизу, скло і тонкий світлий відблиск по верхній грані
                for k in (0..shadow_n).rev() {
                    let e = k as f32 * 0.9;
                    self.cv.rect(p.x - e, p.y + 1.5 - e * 0.4, p.w + 2.0 * e, p.h + 2.0 * e, 10.0 + e, [0, 0, 0, shadow_a]);
                }
                self.cv.rect(p.x, p.y, p.w, p.h, 10.0, bg);
                self.cv.rect(p.x + 8.0, p.y + 1.0, p.w - 16.0, 1.0, 0.5, hex(if light { "#99FFFFFF" } else { "#1EFFFFFF" }));
                self.cv.rect_line(p.x, p.y, p.w, p.h, 10.0, hex(if light { "#30000000" } else { "#30FFFFFF" }), p.ch.border.max(1.0));
                if warn > 0 {
                    // стан картки видно й без рамки: легка заливка кольором стану
                    self.cv.rect(p.x, p.y, p.w, p.h, 10.0, hex(if warn >= 2 { "#16FF5A4D" } else { "#12FFB547" }));
                    self.cv.rect_line(p.x, p.y, p.w, p.h, 10.0, hex(if warn >= 2 { BAD } else { WARN }), 2.0);
                }
                if warn == 0 && self.edit {
                    self.cv.rect(p.x, p.y, p.w, p.h, 10.0, hex("#1447A8FF"));
                    self.cv.rect_line(p.x, p.y, p.w, p.h, 10.0, hex("#47A8FF"), 1.5);
                    // «ручка»: три крапки зверху по центру, картку можна взяти
                    for k in -1..=1 {
                        self.cv.circle(p.x + p.w / 2.0 + k as f32 * 6.0, p.y + 5.0, 1.4, hex("#9AD0FF"));
                    }
                }
            }
        }
    }

    /// чи можна перемалювати лише одну картку: нічого, крім неї, не змінилося і поверх карток немає накладок
    fn can_partial(&self, pi: usize, placed: &[Placed], wpx: i32, hpx: i32, s: f32) -> bool {
        let quiet = self.peek.is_none()
            && self.cdrag.is_none()
            && self.drag.is_none()
            && self.slider_drag.is_none()
            && !self.edit
            && !self.ghost
            && self.undo.is_none()
            && self.card_hover.is_none()
            && self.flash.map_or(true, |f| f.1.elapsed().as_millis() >= 1600);
        if !quiet || self.bits.is_null() || self.frames == 0 || wpx != self.wpx || hpx != self.hpx || (s - self.cv.s).abs() > 1e-6 || placed.len() != self.placed.len() {
            return false;
        }
        let same = placed.iter().zip(self.placed.iter()).all(|(a, b)| a.idx == b.idx && a.x == b.x && a.y == b.y && a.w == b.w && a.h == b.h);
        let Some(p) = placed.iter().find(|p| p.idx == pi) else { return false };
        same && (!self.inside || p.y * s > 60.0)
    }

    unsafe fn present(&mut self, dirty: Option<(i32, i32, i32, i32)>) {
        let src = self.cv.pm.data();
        let dst = std::slice::from_raw_parts_mut(self.bits, src.len());
        let (r0, r1) = match dirty {
            Some((_, y0, _, y1)) => ((y0 as usize * self.wpx as usize * 4).min(src.len()), (y1 as usize * self.wpx as usize * 4).min(src.len())),
            None => (0, src.len()),
        };
        for (d, s) in dst[r0..r1].chunks_exact_mut(4).zip(src[r0..r1].chunks_exact(4)) {
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = s[3];
        }
        let size = SIZE { cx: self.wpx, cy: self.hpx };
        let src_pt = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: (self.env.cfg.f("opacity", 1.0).clamp(0.05, 1.0) * 255.0) as u8, AlphaFormat: AC_SRC_ALPHA as u8 };
        for (i, hw) in self.wins.iter().enumerate() {
            let (x, y) = self.win_pos(i, self.wpx, self.hpx);
            let pt = POINT { x, y };
            if let Some((x0, y0, x1, y1)) = dirty {
                let rc = RECT { left: x0, top: y0, right: x1, bottom: y1 };
                let info = UPDATELAYEREDWINDOWINFO {
                    cbSize: std::mem::size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
                    hdcDst: HDC::default(),
                    pptDst: &pt,
                    psize: &size,
                    hdcSrc: self.memdc,
                    pptSrc: &src_pt,
                    crKey: COLORREF(0),
                    pblend: &blend,
                    dwFlags: ULW_ALPHA,
                    prcDirty: &rc,
                };
                let _ = UpdateLayeredWindowIndirect(*hw, &info);
            } else {
                let _ = UpdateLayeredWindow(*hw, None, Some(&pt), Some(&size), Some(self.memdc), Some(&src_pt), COLORREF(0), Some(&blend), ULW_ALPHA);
            }
        }
        self.frames += 1;
    }

    fn hit(&self, lp: LPARAM) -> Option<(usize, i32)> {
        let x = (lp.0 & 0xFFFF) as i16 as f32;
        let y = ((lp.0 >> 16) & 0xFFFF) as i16 as f32;
        self.cv.hits.iter().rev().find(|h| x >= h.x0 && x < h.x1 && y >= h.y0 && y < h.y1).map(|h| (h.card, h.id))
    }

    fn card_at(&self, x: f32, y: f32) -> Option<usize> {
        let s = self.cv.s;
        self.placed.iter().find(|p| x >= p.x * s && x < (p.x + p.w) * s && y >= p.y * s && y < (p.y + p.h) * s).map(|p| p.idx)
    }

    /// Події живуть в Env, а для оновлення їм самим потрібен Env: на час виклику виймаємо їх звідти
    fn with_agenda(&mut self, f: impl FnOnce(&mut agenda::Agenda, &Env)) {
        let mut a = std::mem::replace(&mut self.env.agenda, agenda::Agenda::new());
        f(&mut a, &self.env);
        self.env.agenda = a;
    }

    fn do_tick(&mut self) {
        if let Some(d) = &self.demo {
            let k = d.trim_end_matches('?');
            self.card_hover = (0..self.cards.len()).find(|&i| self.cards[i].key() == k).map(|i| (i, Instant::now() - std::time::Duration::from_secs(5)));
            self.hover = self.card_hover.filter(|_| d.ends_with('?')).map(|c| (c.0, HELP_HIT));
        }
        self.sync_mouse(); // і для щойно доданих моніторів, і після правки config.json
        if self.bye {
            return;
        }
        self.env.now = Local::now();
        self.env.tick += 1;
        if self.env.cfg.show("calendar") || self.env.cfg.show("date") {
            self.with_agenda(|a, env| a.tick(env));
        }
        self.asleep.resize(self.cards.len(), false);
        for (i, c) in self.cards.iter_mut().enumerate() {
            // прихована картка спить: ні запитів, ні потоків, ні попереджень. Винятки: розпочате (таймер, запис, скачування)
            // доводимо до кінця, а погода дає схід і захід картці «Місяць і день»
            let k = c.key();
            if self.env.cfg.show(&k) || c.hold() || (k == "weather" && self.env.cfg.show("moon")) {
                self.asleep[i] = false;
                c.tick(&mut self.env);
            } else if !self.asleep[i] {
                self.asleep[i] = true;
                c.sleep();
            }
        }
        self.housekeeping();
        if !self.bye {
            self.update_poll();
        }
    }

    /// Тиха перевірка оновлень: за 15 с після старту й далі раз на добу (checkUpdates:false вимикає); без жодних вікон.
    /// З autoUpdate нова версія ще й сама завантажується і встановлюється, коли віджетом ніхто не користується
    fn update_poll(&mut self) {
        let auto = self.env.cfg.b("autoUpdate", false);
        if auto && self.env.tick >= 15 {
            self.auto_update();
        }
        if self.env.tick < 15 || !(auto || self.env.cfg.b("checkUpdates", true)) || self.upd_next.map_or(false, |t| Instant::now() < t) {
            return;
        }
        match update::cached(&self.env) {
            Some((age, r)) if age < 86400 => {
                self.upd_next = Some(Instant::now() + std::time::Duration::from_secs(86400 - age));
                self.set_update(&r);
            }
            _ => {
                self.upd_next = Some(Instant::now() + std::time::Duration::from_secs(86400));
                update::check_bg(&self.env);
            }
        }
    }

    fn auto_update(&mut self) {
        let Some((v, u)) = self.upd.clone() else { return };
        if self.upd_ready.as_ref().map_or(false, |r| r.0 == v) {
            if self.quiet() {
                self.apply_update();
            }
        } else if self.upd_job.is_none() && self.upd_retry.map_or(true, |t| Instant::now() >= t) {
            self.env.log(&format!("автооновлення: завантажую {v}"));
            self.upd_job = Some(v);
            update::fetch(&self.env, u);
        }
    }

    /// Перезапуск зараз нікому не завадить: курсор не на віджеті, нічого не тягнуть, не записують, таймер не йде
    fn quiet(&self) -> bool {
        !self.edit && self.drag.is_none() && self.cdrag.is_none() && self.slider_drag.is_none() && self.peek.is_none() && self.undo.is_none() && shell::top_menu().is_none() && !self.over_widget() && !self.cards.iter().any(|c| c.hold())
    }

    /// Користувач попросив оновитись: завантажити (якщо ще ні) і встановити відразу
    fn update_now(&mut self, v: String, u: String) {
        if self.upd_ready.as_ref().map_or(false, |r| r.0 == v) {
            self.apply_update();
            return;
        }
        self.env.toast.push(("Оновлення віджета".into(), format!("Завантажую {v}…")));
        self.upd_now = true;
        if self.upd_job.is_none() {
            self.upd_job = Some(v);
            update::fetch(&self.env, u);
        }
    }

    fn apply_update(&mut self) {
        if self.bye {
            return;
        }
        let Some((v, p)) = self.upd_ready.take() else { return };
        match update::apply(&self.env, std::path::Path::new(&p)) {
            Ok(()) => {
                self.env.log(&format!("оновлено до {v}, перезапуск"));
                self.upd = None;
                self.bye = true;
                unsafe { PostQuitMessage(0) };
            }
            Err(e) => self.update_failed(e),
        }
    }

    /// Ручне оновлення каже про помилку вголос, автоматичне - лише в журнал і пробує знову за 6 годин
    fn update_failed(&mut self, e: String) {
        self.upd_retry = Some(Instant::now() + std::time::Duration::from_secs(6 * 3600));
        if std::mem::take(&mut self.upd_now) {
            self.env.toast.push(("Оновлення віджета".into(), format!("Не вдалось: {e}")));
        } else {
            self.env.log(&format!("автооновлення не вдалось: {e}"));
        }
    }

    fn set_update(&mut self, r: &str) {
        let new = if update::newer(r) {
            let (v, u) = r.split_once('|').unwrap_or((r, ""));
            (self.env.cfg.s("skipUpdate", "") != v).then(|| (v.to_string(), u.to_string()))
        } else {
            None
        };
        if new != self.upd {
            self.upd = new;
            self.render();
        }
    }

    fn z(&self, after: HWND) {
        // над меню робочого столу (ПКМ по столу) не піднімаємось: ставимо віджет відразу під меню
        let after = if after == HWND_TOPMOST { shell::top_menu().unwrap_or(after) } else { after };
        for hw in &self.wins {
            unsafe {
                let _ = SetWindowPos(*hw, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }

    /// Монітор під'єднали, від'єднали, змінили роздільність чи панель задач: переставляємо віджет без перезапуску.
    /// config.json не міняємо, тож коли потрібний монітор повернеться, віджет повернеться на нього сам
    fn check_monitors(&mut self) {
        let now = monitors();
        if now.is_empty() || now == self.mons || self.drag.is_some() || self.cdrag.is_some() {
            self.mons_new = None;
            return;
        }
        if self.mons_new.as_ref() != Some(&now) {
            self.mons_new = Some(now); // під час перемикання набір кілька разів міняється: чекаємо, поки усталиться
            return;
        }
        self.mons_new = None;
        if self.pinned {
            // вікна вбудовано в робочий стіл, який Windows теж перебудовує: надійніше стартувати заново
            if !self.cards.iter().any(|c| c.hold()) && shell::restart() {
                self.env.log("монітори змінились, перезапуск");
                self.bye = true;
                unsafe { PostQuitMessage(0) };
            }
            return;
        }
        self.mons = now;
        self.main_mon = pick_mon(&self.mons, &self.env.cfg.s("monitor", ""));
        let need = if self.env.cfg.b("mirror", false) { self.mons.len() } else { 1 };
        unsafe {
            while self.wins.len() > need {
                if let Some(h) = self.wins.pop() {
                    let _ = DestroyWindow(h);
                }
            }
            while self.wins.len() < need {
                let Some(h) = make_win() else { break };
                let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
                self.wins.push(h);
            }
        }
        let wa = self.mons[self.main_mon].wa;
        let (x, y) = start_anchor(&self.env.cfg, wa, self.dpi);
        self.anchor = ((x - self.dx).max(wa.left), y);
        self.wpx = 0; // розмір і місце вікон рахуються заново, як під час старту
        self.env.log(&format!("монітори змінились: {} шт., віджет на {}", self.mons.len(), self.mons[self.main_mon].name));
        self.render();
        self.z(if self.top || self.desk_up || self.peek.is_some() { HWND_TOPMOST } else { HWND_BOTTOM });
    }

    /// раз на секунду: порядок вікон (Win+D), зміна конфігу, режим редагування, сповіщення
    fn housekeeping(&mut self) {
        if shell::TRAY_LOST.swap(false, std::sync::atomic::Ordering::SeqCst) {
            shell::tray_add(self.wins[0], &self.env.root);
            self.env.log("Explorer перезапустився: значок у треї додано знову");
        }
        self.check_monitors();
        if self.bye {
            return;
        }
        let sl = shell::system_light();
        if sl != self.sys_light {
            self.sys_light = sl;
            self.render();
        }
        if !self.top && !self.pinned {
            let ds = shell::desktop_shown();
            if ds != self.desk_up {
                self.desk_up = ds;
                self.z(if ds { HWND_TOPMOST } else { HWND_BOTTOM });
            }
            if self.peek.is_none() && self.env.tick % 10 == 0 && !self.desk_up && self.wins.iter().any(|h| shell::has_visible_below(*h)) {
                self.z(HWND_BOTTOM);
            }
        }
        if std::mem::take(&mut self.env.cfg_saved) {
            self.stamp = shell::cfg_stamp(&self.env);
        }
        if self.env.tick % 3 == 0 {
            let st = shell::cfg_stamp(&self.env);
            // файлу на мить немає (редактор його підміняє) або йде запис екрана - перезапуск почекає
            if self.stamp.is_some() && st.is_some() && st != self.stamp && !self.cards.iter().any(|c| c.busy()) {
                if self.env.cfg.file_ok() {
                    self.env.log("config змінено, перезапуск");
                    self.bye = true;
                    shell::restart();
                    unsafe { PostQuitMessage(0) };
                } else {
                    // помилка в JSON: працюємо зі старими налаштуваннями й не затираємо файл, поки його не виправлять
                    self.stamp = st;
                    self.env.cfg.broken = true;
                    self.env.toast.push(("Помилка в config.json".into(), CFG_BAD.into()));
                }
            }
        }
        if self.edit && Instant::now() > self.edit_until {
            self.edit = false;
            self.cdrag = None;
        }
        for (t, x) in std::mem::take(&mut self.env.toast) {
            self.env.log(&format!("toast: {t} - {x}"));
            shell::balloon(self.wins[0], &t, &x);
        }
    }

    fn housekeeping_toasts(&mut self) {
        for (t, x) in std::mem::take(&mut self.env.toast) {
            self.env.log(&format!("toast: {t} - {x}"));
            shell::balloon(self.wins[0], &t, &x);
        }
    }

    /// clickThrough: вікна віджета прозорі для миші (кліки, колесо й наведення йдуть у те, що під ними).
    /// На час перетягування карток миша працює завжди
    fn sync_mouse(&mut self) {
        let off = self.env.cfg.b("clickThrough", false) && !self.edit || self.demo.is_some();
        let mut changed = false;
        for hw in &self.wins {
            unsafe {
                let ex = GetWindowLongW(*hw, GWL_EXSTYLE) as u32;
                let want = if off { ex | WS_EX_TRANSPARENT.0 } else { ex & !WS_EX_TRANSPARENT.0 };
                if ex != want {
                    SetWindowLongW(*hw, GWL_EXSTYLE, want as i32);
                    changed = true;
                }
            }
        }
        if changed && off && self.demo.is_none() {
            self.card_hover = None;
            self.hover = None;
            self.inside = false;
            self.bar_open = false;
        }
    }

    fn save(&mut self) {
        shell::save_cfg(&self.env);
        self.stamp = shell::cfg_stamp(&self.env);
    }

    fn save_placement(&mut self) {
        let keys = |col: u8| -> Vec<serde_json::Value> { self.order.iter().filter(|(_, c)| *c == col).map(|(i, _)| serde_json::Value::String(self.cards[*i].key())).collect() };
        let mut pl = serde_json::json!({ "right": keys(0), "left": keys(1) });
        for (c, name) in COL_NAMES.iter().enumerate().skip(2) {
            let k = keys(c as u8);
            if !k.is_empty() {
                pl[*name] = serde_json::Value::Array(k);
            }
        }
        self.env.cfg.v["placement"] = pl;
        self.save();
    }

    /// перенесення з меню «Віджети»: dst - картка, біля якої скидаємо (-2 = нова крайня ліва колонка)
    fn move_card(&mut self, src: usize, dst: isize, after: bool) {
        let Some(pos) = self.order.iter().position(|(i, _)| *i == src) else { return };
        self.flash = Some((src, Instant::now()));
        let item = self.order.remove(pos);
        if dst < 0 {
            self.order.push((item.0, (NCOL - 1) as u8));
        } else if let Some(tp) = self.order.iter().position(|(i, _)| *i == dst as usize) {
            let col = self.order[tp].1;
            self.order.insert(if after { tp + 1 } else { tp }, (item.0, col));
        } else {
            self.order.insert(pos, item);
            return;
        }
        self.save_placement();
    }

    fn apply_drop(&mut self) {
        let Some(cd) = self.cdrag.take() else { return };
        let (Some((t, after)), true) = (cd.drop, cd.moved) else { return };
        let Some(pos) = self.order.iter().position(|(i, _)| *i == cd.idx) else { return };
        let item = self.order.remove(pos);
        if t == usize::MAX {
            // скидання в порожню крайню ліву колонку
            self.order.push((item.0, (NCOL - 1) as u8));
            self.save_placement();
            return;
        }
        let Some(tp) = self.order.iter().position(|(i, _)| *i == t) else {
            self.order.insert(pos, item);
            return;
        };
        let col = self.order[tp].1;
        self.order.insert(if after { tp + 1 } else { tp }, (item.0, col));
        self.save_placement();
    }

    fn update_drop(&mut self, lp: LPARAM) {
        let x = (lp.0 & 0xFFFF) as i16 as f32 / self.cv.s;
        let y = ((lp.0 >> 16) & 0xFFFF) as i16 as f32 / self.cv.s;
        let Some(cd) = &self.cdrag else { return };
        let me = cd.idx;
        let mut drop = None;
        if self.ghost && x < self.env.cfg.width() + 8.0 {
            drop = Some((usize::MAX, true));
        } else if let Some(p) = self.placed.iter().find(|p| p.idx != me && x >= p.x && x < p.x + p.w && y >= p.y && y < p.y + p.h) {
            drop = Some((p.idx, if self.env.horiz { x > p.x + p.w / 2.0 } else { y > p.y + p.h / 2.0 }));
        } else if let Some(n) = self.placed.iter().filter(|p| p.idx != me).min_by(|a, b| ((a.x + a.w / 2.0 - x).abs()).partial_cmp(&(b.x + b.w / 2.0 - x).abs()).unwrap()) {
            // порожнє місце: у кінець найближчої колонки або на найближче місце за висотою
            let col: Vec<&Placed> = self.placed.iter().filter(|p| p.idx != me && (p.x - n.x).abs() < 1.0).collect();
            if let Some(last) = col.iter().max_by(|a, b| a.y.partial_cmp(&b.y).unwrap()) {
                if y > last.y + last.h {
                    drop = Some((last.idx, true));
                } else if let Some(first) = col.iter().min_by(|a, b| a.y.partial_cmp(&b.y).unwrap()) {
                    if y < first.y {
                        drop = Some((first.idx, false));
                    }
                }
            }
        }
        if let Some(cd) = &mut self.cdrag {
            cd.drop = drop;
            cd.moved = true;
        }
    }

    fn menu_state(&self) -> shell::MenuState {
        // порядок як на екрані: спершу права колонка (верхній ряд), потім ліва (нижній); назви телефонів - з іменем
        let mut ord: Vec<(usize, u8)> = self.order.clone();
        ord.sort_by_key(|(_, c)| *c); // стабільно: спершу права колонка, далі лівіші
        let keys = ord
            .iter()
            .map(|(i, col)| {
                let c = &self.cards[*i];
                let k = c.key();
                let label = if k.starts_with("phone") { c.title().unwrap_or_else(|| shell::card_name(&k)) } else { shell::card_name(&k) };
                (*i, k.clone(), label, self.env.cfg.show(&k), *col)
            })
            .collect();
        let led = match self.env.cfg.get("diskLeds") {
            Some(serde_json::Value::Bool(false)) => "off".to_string(),
            Some(serde_json::Value::String(s)) if s == "removable" || s == "off" => s.clone(),
            _ => "all".to_string(),
        };
        shell::MenuState { theme: self.env.cfg.s("theme", "auto").to_lowercase(), hover_bar: self.env.cfg.b("hoverBar", true), card_actions: self.env.cfg.b("cardActions", true), no_mouse: self.env.cfg.b("clickThrough", false), details: self.env.cfg.b("cardDetails", true), help: self.env.cfg.b("cardHelp", true), layouts: layouts::list(&self.env.cfg.v), light_sound: self.env.cfg.s("lightSound", "off").to_lowercase(), win_preview: self.env.cfg.s("windowsView", "icons") == "preview", rec_button: cards::rec::button_mode(&self.env.cfg), auto_update: self.env.cfg.b("autoUpdate", false), only_shows: false, pos: None, horiz: self.env.horiz, mons: self.mon_menu(), icons: self.env.root.join("icons"), edit: self.edit, locked: self.env.cfg.b("locked", false), mirror: self.env.cfg.b("mirror", false), keys, drives_show: self.env.cfg.s("drivesShow", "all").to_lowercase(), led_mode: led, update: self.upd.as_ref().map(|u| u.0.clone()), far_empty: !self.order.iter().any(|(_, c)| *c as usize >= NCOL - 1) }
    }

    /// true - віджет закривається
    fn on_menu(&mut self, id: usize) -> bool {
        use shell::*;
        match id {
            0 => {}
            ID_EDIT => {
                if !self.edit && !self.env.horiz && !self.spilled.is_empty() {
                    // що автоматично пішло в третю колонку, у режимі перетягування стає справжнім розташуванням
                    let sp = std::mem::take(&mut self.spilled);
                    for (i, c) in self.order.iter_mut() {
                        if sp.contains(i) {
                            *c = (NCOL - 1) as u8;
                        }
                    }
                    self.save_placement();
                }
                self.edit = !self.edit;
                self.edit_until = Instant::now() + std::time::Duration::from_secs(120);
                self.sync_mouse();
                self.cdrag = None;
            }
            ID_NOMOUSE => {
                let v = !self.env.cfg.b("clickThrough", false);
                self.env.cfg.v["clickThrough"] = serde_json::json!(v);
                self.save();
                self.sync_mouse();
                if v {
                    self.env.toast.push(("Віджет не реагує на мишу".into(), "Повернути: правий клік по значку в треї › «Реакція на мишу»".into()));
                }
            }
            ID_LOCK => {
                let v = !self.env.cfg.b("locked", false);
                self.env.cfg.v["locked"] = serde_json::json!(v);
                self.save();
            }
            i if (ID_MON..ID_MON + 10).contains(&i) => {
                let ord = self.mon_order();
                if i == ID_MON {
                    self.env.cfg.v["mirror"] = serde_json::json!(true);
                } else if let Some(&mi) = ord.get(i - ID_MON - 1) {
                    self.env.cfg.v["mirror"] = serde_json::json!(false);
                    self.env.cfg.v["monitor"] = serde_json::json!(self.mons[mi].name.clone());
                } else {
                    return false;
                }
                self.save();
                restart();
                return true;
            }
            ID_MIRROR => {
                let v = !self.env.cfg.b("mirror", false);
                self.env.cfg.v["mirror"] = serde_json::json!(v);
                self.save();
                restart();
                return true;
            }
            ID_AUTOSTART => set_autostart(!autostart_on()),
            ID_OPENCFG => open_path(&self.env.cfg.path),
            ID_HELP => open_path(std::path::Path::new(HELP_URL)),
            i if (shell::ID_THEME..shell::ID_THEME + 3).contains(&i) => {
                self.env.cfg.v["theme"] = serde_json::json!(["auto", "dark", "light"][i - shell::ID_THEME]);
                self.save();
            }
            ID_ACTIONS => {
                let v = !self.env.cfg.b("cardActions", true);
                self.env.cfg.v["cardActions"] = serde_json::json!(v);
                self.card_hover = None;
                self.save();
            }
            ID_DETAILS | ID_CARDHELP => {
                let k = if id == ID_DETAILS { "cardDetails" } else { "cardHelp" };
                let v = !self.env.cfg.b(k, true);
                self.env.cfg.v[k] = serde_json::json!(v);
                self.card_hover = None;
                self.save();
            }
            ID_HOVERBAR => {
                let v = !self.env.cfg.b("hoverBar", true);
                self.env.cfg.v["hoverBar"] = serde_json::json!(v);
                self.save();
            }
            ID_REFRESH => {
                for c in self.cards.iter_mut() {
                    c.refresh();
                }
                self.env.agenda.refresh();
                self.env.log("refresh all");
                self.do_tick();
            }
            ID_UPDATE => update::check(&self.env),
            ID_UPDATE_NOW => {
                if let Some((v, u)) = self.upd.clone() {
                    self.update_now(v, u);
                }
            }
            // поки config.json пошкоджений, зберегти нічого не можна - кажемо про це, а не вдаємо, що вийшло
            i if (i == ID_LAY_SAVE || (ID_LAY..ID_LAY_DEL + 50).contains(&i)) && self.env.cfg.broken => {
                self.env.toast.push(("Помилка в config.json".into(), CFG_BAD.into()));
            }
            ID_LAY_SAVE => {
                let l = layouts::list(&self.env.cfg.v);
                let start = l.iter().find(|x| x.1).map(|x| x.0.clone()).unwrap_or_else(|| layouts::free_name(&self.env.cfg.v));
                if let Some(name) = layouts::ask_name(&start) {
                    let exists = l.iter().find(|x| x.0 == name);
                    if exists.is_none() && l.len() >= layouts::MAX {
                        self.say("Збережених розташувань забагато, спершу видаліть якесь.", MB_OK | MB_ICONINFORMATION);
                    } else if exists.map_or(true, |x| x.1) || self.say(&format!("«{name}» уже є. Замінити поточним розташуванням?"), MB_YESNO | MB_ICONQUESTION).0 == 6 {
                        layouts::store(&mut self.env.cfg.v, &name);
                        self.save();
                    }
                }
            }
            i if (ID_LAY..ID_LAY + layouts::MAX + 1).contains(&i) => {
                let Some((name, on)) = layouts::list(&self.env.cfg.v).into_iter().nth(i - ID_LAY) else { return false };
                let ask = "Віджет перезапуститься: таймер скинеться, а запис екрана чи скачування перерветься. Продовжити?";
                if !on && (!self.cards.iter().any(|c| c.hold()) || self.say(ask, MB_YESNO | MB_ICONQUESTION).0 == 6) && layouts::apply(&mut self.env.cfg.v, &name) {
                    self.save();
                    self.env.log(&format!("розташування: {name}"));
                    restart();
                    return true;
                }
            }
            i if (ID_LAY_DEL..ID_LAY_DEL + layouts::MAX + 1).contains(&i) => {
                if let Some((name, _)) = layouts::list(&self.env.cfg.v).into_iter().nth(i - ID_LAY_DEL) {
                    if self.say(&format!("Видалити збережене розташування «{name}»?"), MB_YESNO | MB_ICONQUESTION).0 == 6 {
                        layouts::remove(&mut self.env.cfg.v, &name);
                        self.save();
                    }
                }
            }
            i if (ID_LSND..ID_LSND + 3).contains(&i) => {
                let mode = ["off", "beep", "voice"][i - ID_LSND];
                self.env.cfg.v["lightSound"] = serde_json::json!(mode);
                self.save();
                if mode != "off" {
                    cards::light::ring(&self.env, mode); // відразу чути, як це звучатиме
                }
            }
            ID_WVIEW | 231 => {
                self.env.cfg.v["windowsView"] = serde_json::json!(if id == ID_WVIEW { "icons" } else { "preview" });
                self.save();
            }
            i if (ID_RECBTN..ID_RECBTN + 3).contains(&i) => {
                self.env.cfg.v["recButton"] = serde_json::json!(cards::rec::BUTTON_MODES[i - ID_RECBTN]);
                self.save();
            }
            ID_AUTOUPD => {
                let v = !self.env.cfg.b("autoUpdate", false);
                self.env.cfg.v["autoUpdate"] = serde_json::json!(v);
                self.upd_retry = None;
                self.save();
            }
            ID_UPDATE_SKIP => {
                if let Some((v, _)) = self.upd.take() {
                    self.upd_now = false; // якщо вже завантажується - не встановлювати
                    self.upd_ready = None;
                    if let Some(o) = self.env.cfg.v.as_object_mut() {
                        o.insert("skipUpdate".into(), serde_json::Value::String(v));
                    }
                    self.save();
                    self.render();
                }
            }
            ID_RESTART => {
                restart();
                return true;
            }
            ID_EXIT => return true,
            ID_MODE | 301 => {
                if (id == 301) != self.env.horiz {
                    self.switch_layout();
                    return true;
                }
            }
            ID_MOVE => {
                if let Some((src, dst, after)) = shell::take_move() {
                    self.move_card(src, dst, after);
                }
            }
            i if (ID_SHOW..ID_SHOW + 100).contains(&i) => {
                if let Some(c) = self.cards.get(i - ID_SHOW) {
                    let k = c.key();
                    let on = !self.env.cfg.show(&k);
                    self.env.cfg.v["show"][&k] = serde_json::json!(on);
                    self.save();
                }
            }
            ID_LIST | 201 => {
                self.env.cfg.v["drivesShow"] = serde_json::json!(if id == ID_LIST { "all" } else { "removable" });
                self.save();
            }
            ID_LED..=212 => {
                self.env.cfg.v["diskLeds"] = serde_json::json!(["all", "removable", "off"][id - ID_LED]);
                self.save();
            }
            _ => {}
        }
        self.env.now = Local::now();
        self.render();
        false
    }

    /// позиція запам'ятовується окремо для кожного режиму (layoutPos)
    fn switch_layout(&mut self) {
        let (cur, new) = if self.env.horiz { ("horizontal", "vertical") } else { ("vertical", "horizontal") };
        let mut lp = self.env.cfg.v.get("layoutPos").and_then(|v| v.as_object().cloned()).unwrap_or_default();
        let v = &self.env.cfg.v;
        lp.insert(cur.into(), serde_json::json!({ "left": v.get("left").cloned().unwrap_or(serde_json::Value::Null), "top": v.get("top").cloned().unwrap_or(serde_json::Value::Null), "monitor": v.get("monitor").cloned().unwrap_or(serde_json::Value::Null) }));
        let sv = lp.get(new).cloned();
        self.env.cfg.v["layout"] = serde_json::json!(new);
        let obj = self.env.cfg.v.as_object_mut().unwrap();
        match sv {
            Some(sv) if !sv["top"].is_null() => {
                if sv["left"].is_null() {
                    obj.remove("left");
                } else {
                    obj.insert("left".into(), sv["left"].clone());
                }
                obj.insert("top".into(), sv["top"].clone());
                if let Some(m) = sv["monitor"].as_str().filter(|m| !m.is_empty()) {
                    obj.insert("monitor".into(), serde_json::json!(m));
                }
            }
            _ => {
                obj.remove("left");
                obj.insert("top".into(), serde_json::json!(8));
            }
        }
        obj.insert("layoutPos".into(), serde_json::Value::Object(lp));
        self.save();
        shell::restart();
    }

    /// Меню; після перемикання віджета список відкривається знову на тому ж місці, щоб відмітити кілька підряд
    fn run_menu(&mut self, hwnd: HWND) -> bool {
        let st = self.menu_state();
        let (mut id, mut pos) = shell::popup_menu(hwnd, &st);
        loop {
            let again = id == shell::ID_MOVE || (shell::ID_SHOW..shell::ID_SHOW + 100).contains(&id);
            if self.on_menu(id) {
                return true;
            }
            if !again {
                if let Some(f) = &mut self.flash {
                    f.1 = Instant::now(); // меню було відкрите - відлік підсвітки з моменту закриття
                }
                return false;
            }
            let mut st = self.menu_state();
            st.only_shows = true;
            st.pos = Some(pos);
            (id, pos) = shell::popup_menu(hwnd, &st);
        }
    }

    /// індекси моніторів: основний першим
    fn mon_order(&self) -> Vec<usize> {
        let mut o: Vec<usize> = (0..self.mons.len()).filter(|&i| self.mons[i].primary).collect();
        o.extend((0..self.mons.len()).filter(|&i| !self.mons[i].primary));
        o
    }

    fn mon_menu(&self) -> Vec<(String, bool)> {
        let names = ["Основний", "Другий", "Третій", "Четвертий"];
        self.mon_order().iter().enumerate().map(|(k, &i)| (names.get(k).map(|s| s.to_string()).unwrap_or(format!("Монітор {}", k + 1)), i == self.main_mon)).collect()
    }

    fn mon_at(&self, p: POINT) -> usize {
        self.mons.iter().position(|m| p.x >= m.wa.left && p.x < m.wa.right && p.y >= m.wa.top && p.y < m.wa.bottom).unwrap_or(self.main_mon)
    }

    fn drag_move(&mut self) {
        let Some(d) = &self.drag else { return };
        let mut cur = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut cur);
        }
        let (nx, ny) = (d.pos0.0 + cur.x - d.cur0.x, d.pos0.1 + cur.y - d.cur0.y);
        // простий клік із тремтінням миші не має зсувати віджет до сітки
        if !d.moved && (cur.x - d.cur0.x).abs() <= 3 && (cur.y - d.cur0.y).abs() <= 3 {
            return;
        }
        let mi = self.mon_at(cur);
        let wa = self.mons[mi].wa;
        let (mut rx, mut ry) = ((nx - wa.left) as f64, (ny - wa.top) as f64);
        let g = self.env.cfg.f("grid", 10.0) * self.dpi as f64;
        let th = self.env.cfg.f("snap", 12.0) * self.dpi as f64;
        if g > 0.0 {
            rx = (rx / g).round() * g;
            ry = (ry / g).round() * g;
        }
        let (ww, wh) = (self.wpx as f64, self.hpx as f64);
        let (aw, ah) = ((wa.right - wa.left) as f64, (wa.bottom - wa.top) as f64);
        if th > 0.0 {
            if rx.abs() < th {
                rx = 0.0;
            }
            if (rx + ww - aw).abs() < th {
                rx = aw - ww;
            }
            if ry.abs() < th {
                ry = 0.0;
            }
            if (ry + wh - ah).abs() < th {
                ry = ah - wh;
            }
        }
        rx = rx.clamp(0.0, (aw - ww).max(0.0));
        ry = ry.clamp(0.0, (ah - wh).max(0.0));
        self.main_mon = mi;
        self.anchor = (wa.left + rx as i32, wa.top + ry as i32);
        if let Some(d) = &mut self.drag {
            d.moved = true;
        }
        unsafe { self.present(None) };
    }

    /// Кнопку миші відпустили там, де ми цього не побачили (вікно UAC, Alt+Tab, повз віджет): завершуємо розпочате
    fn release_lost(&mut self) {
        self.pending_menu = false;
        self.act_down = None;
        let slider = self.slider_drag.take();
        if let Some(s) = slider {
            self.cards[s.0].drag_end(&mut self.env);
        }
        if self.cdrag.take().is_some() || slider.is_some() {
            self.render();
        }
        self.drag_end();
    }

    fn drag_end(&mut self) {
        let Some(d) = self.drag.take() else { return };
        if !d.moved {
            return;
        }
        let wa = self.mons[self.main_mon].wa;
        let name = self.mons[self.main_mon].name.clone();
        self.env.cfg.v["monitor"] = serde_json::json!(name);
        self.env.cfg.v["left"] = serde_json::json!(((self.anchor.0 - wa.left) as f32 / self.dpi).round() as i64);
        self.env.cfg.v["top"] = serde_json::json!(((self.anchor.1 - wa.top) as f32 / self.dpi).round() as i64);
        self.save();
        self.env.log(&format!("drag end ({},{}) screen={}", self.anchor.0, self.anchor.1, self.env.cfg.s("monitor", "")));
        if !self.top && !self.pinned {
            self.z(if self.desk_up { HWND_TOPMOST } else { HWND_BOTTOM });
        }
        self.render();
    }

    fn over_widget(&self) -> bool {
        let mut p = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
            self.wins.iter().any(|h| {
                let mut r = RECT::default();
                GetWindowRect(*h, &mut r).is_ok() && p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
            })
        }
    }

    /// ЛКМ по іконці в треї: показати віджет над вікнами (без меню) або сховати
    fn toggle_peek(&mut self) {
        if self.top || self.pinned || self.desk_up {
            return;
        }
        if self.peek.is_some() {
            self.end_peek();
            return;
        }
        // клік, що щойно сховав віджет (поза ним), не піднімає його знову; подвійний клік теж
        if self.peek_ended.elapsed().as_millis() < 500 {
            return;
        }
        // над повноекранною грою чи відео не піднімаємось
        let busy = unsafe { windows::Win32::UI::Shell::SHQueryUserNotificationState().map_or(false, |s| matches!(s.0, 2..=4)) };
        if busy {
            return;
        }
        let fg = unsafe { GetForegroundWindow().0 as isize };
        let now = Instant::now();
        self.peek = Some(Peek { born: now, last_active: now, fg });
        self.z(HWND_TOPMOST);
        self.render();
    }

    fn end_peek(&mut self) {
        if self.peek.take().is_some() {
            self.peek_ended = Instant::now();
            self.card_hover = None;
            self.z(if self.desk_up { HWND_TOPMOST } else { HWND_BOTTOM });
            self.render();
        }
    }

    /// викликається таймером (50 мс): авто-ховання піднятого віджета
    fn peek_tick(&mut self) {
        let Some(pk) = &self.peek else { return };
        let secs = self.env.cfg.f("peekSeconds", 5.0).max(1.0);
        let (born, last, fg0) = (pk.born, pk.last_active, pk.fg);
        let busy = self.drag.is_some() || self.cdrag.is_some() || self.edit || shell::top_menu().is_some() || self.over_widget();
        if busy {
            if let Some(p) = self.peek.as_mut() {
                p.last_active = Instant::now();
            }
        }
        let el = born.elapsed();
        let mut end = el.as_secs() >= 60 || (!busy && last.elapsed().as_secs_f64() >= secs);
        if el.as_millis() > 300 && !self.over_widget() {
            unsafe {
                // клік у будь-якому місці поза віджетом, Esc, Alt+Tab (інше активне вікно)
                if GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000 != 0 || GetAsyncKeyState(VK_ESCAPE.0 as i32) as u16 & 0x8000 != 0 {
                    end = true;
                }
                let fg = GetForegroundWindow().0 as isize;
                if fg != fg0 && fg != 0 && el.as_millis() > 600 && !self.wins.iter().any(|h| h.0 as isize == fg) {
                    end = true;
                }
            }
        }
        if end {
            self.end_peek();
        }
    }

    fn on_update(&mut self, sub: &str, res: Result<String, String>) {
        match (sub, res) {
            ("bg", Ok(r)) => self.set_update(&r),
            ("bg", Err(e)) => self.env.log(&format!("update bg: {e}")),
            ("check", Ok(r)) if !update::newer(&r) => {
                self.say(&format!("У вас остання версія ({}).", update::VERSION), MB_OK | MB_ICONINFORMATION);
            }
            ("check", Ok(r)) => {
                let (ver, url) = r.split_once('|').unwrap_or((&r, ""));
                let q = format!("Доступна версія {ver} (у вас {}).\nЗавантажити й встановити? Віджет перезапуститься.", update::VERSION);
                if self.say(&q, MB_YESNO | MB_ICONQUESTION).0 == 6 {
                    self.update_now(ver.to_string(), url.to_string());
                }
            }
            ("ready", Ok(p)) => {
                if let Some(v) = self.upd_job.take() {
                    self.upd_ready = Some((v, p));
                    if self.upd_now {
                        self.apply_update();
                    }
                }
            }
            ("ready", Err(e)) => {
                self.upd_job = None;
                self.update_failed(e);
            }
            ("check", Err(e)) => {
                self.say(&format!("Не вдалося перевірити оновлення:\n{e}"), MB_OK | MB_ICONWARNING);
            }
            _ => {}
        }
    }

    fn say(&self, text: &str, flags: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
        unsafe { MessageBoxW(None, &windows::core::HSTRING::from(text), w!("Desktop Widget"), flags | MB_TOPMOST | MB_SETFOREGROUND) }
    }

    fn drain(&mut self) -> bool {
        let mut any = false;
        while let Ok(m) = self.rx.try_recv() {
            let (ck, sub) = m.key.split_once('|').unwrap_or((&m.key, ""));
            if ck == "update" {
                self.on_update(sub, m.res);
                any = true;
                continue;
            }
            if ck == "events" {
                let sub = sub.to_string();
                self.with_agenda(|a, env| a.data(&sub, m.res, env));
                any = true;
                continue;
            }
            if let Some(c) = self.cards.iter_mut().find(|c| c.key() == ck) {
                if !m.bin.is_empty() {
                    c.data_bin(sub, m.bin, &mut self.env);
                } else {
                    c.data(sub, m.res, &mut self.env);
                }
                any = true;
            }
        }
        any
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_MENUDRAG {
        return shell::on_menu_drag(wp, lp); // меню відкрите зсередини run_menu, тож APP тут уже позичений
    }
    if msg == shell::taskbar_msg() && msg != 0 {
        shell::TRAY_LOST.store(true, std::sync::atomic::Ordering::SeqCst); // значок поверне housekeeping
    }
    let handled = APP.with(|cell| -> Option<LRESULT> {
        let mut g = cell.try_borrow_mut().ok()?;
        let app = g.as_mut()?;
        if msg == WM_MOUSEMOVE && wp.0 & 1 == 0 {
            app.release_lost(); // MK_LBUTTON немає, а перетягування ще триває
        }
        match msg {
            WM_TIMER => {
                app.peek_tick();
                let now = Local::now();
                if now.second() != app.last_sec {
                    app.last_sec = now.second();
                    app.drain(); // відповіді, що прийшли, поки було відкрите меню чи вікно із запитанням
                    app.do_tick();
                    app.render();
                } else if {
                    let dirt: Vec<usize> = (0..app.cards.len()).filter(|&i| app.visible(i) && app.cards[i].dirty()).collect();
                    if dirt.len() == 1 {
                        app.part = Some(dirt[0]);
                    }
                    !dirt.is_empty()
                } {
                    app.render();
                } else if app.flash.map_or(false, |f| f.1.elapsed().as_millis() < 1600) {
                    app.render();
                } else if app.undo.as_ref().map_or(false, |u| u.2.elapsed().as_secs() >= 6) {
                    app.undo = None;
                    app.render();
                } else if app.card_hover.map_or(false, |(_, t)| {
                    let ms = t.elapsed().as_millis() as i64;
                    let d = app.env.cfg.i("actionDelayMs", 350);
                    ms >= d && ms < d + 220
                }) {
                    app.render(); // fade-in значка дії
                } else if app.card_hover.map_or(false, |(_, t)| {
                    let ms = t.elapsed().as_millis() as i64;
                    let d = app.env.cfg.i("detailsDelayMs", 600);
                    app.env.cfg.b("cardDetails", true) && ms >= d && ms < d + 220
                }) {
                    app.render(); // поява панелі подробиць
                }
                Some(LRESULT(0))
            }
            WM_APP => {
                if app.drain() {
                    app.env.now = Local::now();
                    app.render();
                    app.housekeeping_toasts();
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE if app.slider_drag.is_some() => {
                if let Some((c, lo, hi, x0, x1)) = app.slider_drag {
                    let x = (lp.0 & 0xFFFF) as i16 as f32;
                    let t = ((x - x0) / (x1 - x0)).clamp(0.0, 1.0);
                    let id = lo + (t * (hi - lo) as f32).round() as i32;
                    app.cards[c].click(id, &mut app.env);
                    app.render();
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE if app.cdrag.is_some() => {
                app.update_drop(lp);
                app.render();
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE if app.drag.is_some() => {
                app.drag_move();
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut tme);
                let h = app.hit(lp);
                // панель розкривається біля верхнього краю справа (120x16 логічних px) і тримається, поки курсор над нею
                let sc = app.cv.s.max(0.1);
                let (mx, my) = (((lp.0 & 0xFFFF) as i16 as f32) / sc, (((lp.0 >> 16) & 0xFFFF) as i16 as f32) / sc);
                let lw = app.wpx as f32 / sc;
                let in_zone = mx >= lw - 120.0 && my <= 16.0;
                let in_bar = app.bar_open && mx >= lw - 90.0 && my <= 34.0;
                let open = in_zone || in_bar;
                let ch = app.card_at(((lp.0 & 0xFFFF) as i16) as f32, (((lp.0 >> 16) & 0xFFFF) as i16) as f32);
                let ch_changed = ch != app.card_hover.map(|c| c.0);
                if ch_changed {
                    if let Some(rc) = app.panel_rc.take() {
                        app.panel_gone = Some((rc, Instant::now()));
                    }
                    app.card_hover = ch.map(|i| (i, Instant::now()));
                }
                if h != app.hover || !app.inside || open != app.bar_open || ch_changed {
                    app.hover = h;
                    app.inside = true;
                    app.bar_open = open;
                    app.render();
                }
                Some(LRESULT(0))
            }
            0x02A3 => {
                app.card_hover = None;
                if app.hover.is_some() || app.inside {
                    app.hover = None;
                    app.inside = false;
                    app.bar_open = false;
                    app.render();
                }
                Some(LRESULT(0))
            }
            WM_SETCURSOR => {
                if (lp.0 & 0xFFFF) as u32 == HTCLIENT {
                    let id = if app.hover.is_some() { IDC_HAND } else { IDC_ARROW };
                    if let Ok(c) = LoadCursorW(None, id) {
                        SetCursor(Some(c));
                    }
                    return Some(LRESULT(1));
                }
                None
            }
            WM_LBUTTONDOWN => {
                let (x, y) = ((lp.0 & 0xFFFF) as i16 as f32, ((lp.0 >> 16) & 0xFFFF) as i16 as f32);
                if let Some((r, t)) = app.panel_gone.take() {
                    let (lx, ly) = (x / app.cv.s.max(0.1), y / app.cv.s.max(0.1));
                    if t.elapsed().as_millis() < 400 && lx >= r.0 && lx < r.0 + r.2 && ly >= r.1 && ly < r.1 + r.3 {
                        return Some(LRESULT(0));
                    }
                }
                if app.edit && !matches!(app.hit(lp), Some((usize::MAX, _))) {
                    app.edit_until = Instant::now() + std::time::Duration::from_secs(120);
                    if let Some(i) = app.card_at(x, y) {
                        app.cdrag = Some(CDrag { idx: i, moved: false, drop: None });
                        let _ = SetCapture(hwnd);
                    }
                } else if let Some((usize::MAX, id)) = app.hit(lp) {
                    match id {
                        1 => {
                            app.refresh_until = Some(Instant::now() + std::time::Duration::from_millis(1200));
                            app.on_menu(shell::ID_REFRESH);
                        }
                        2 => {
                            app.on_menu(shell::ID_EDIT);
                        }
                        9101 => {
                            if let Some((k, _, _)) = app.undo.take() {
                                app.env.cfg.v["show"][&k] = serde_json::json!(true);
                                app.save();
                            }
                        }
                        _ => app.pending_menu = true,
                    }
                    app.render();
                } else if let Some((c, id)) = app.hit(lp).filter(|h| h.1 >= 9000) {
                    app.act_down = Some((c, id)); // дію виконаємо при відпусканні на тому самому значку
                    let _ = SetCapture(hwnd);
                } else if let Some((c, id)) = app.hit(lp) {
                    if let Some((lo, hi)) = app.cards[c].slider_range(id) {
                        let x0 = app.cv.hits.iter().filter(|h| h.card == c && h.id >= lo && h.id <= hi).map(|h| h.x0).fold(f32::MAX, f32::min);
                        let x1 = app.cv.hits.iter().filter(|h| h.card == c && h.id >= lo && h.id <= hi).map(|h| h.x1).fold(f32::MIN, f32::max);
                        if x1 > x0 {
                            app.slider_drag = Some((c, lo, hi, x0, x1));
                            let _ = SetCapture(hwnd);
                        }
                    }
                    app.cards[c].click(id, &mut app.env);
                    if id >= 100 && app.cards[c].key() == "windows" {
                        app.end_peek(); // обране вікно не має лишитися під піднятим віджетом
                    }
                    app.env.now = Local::now();
                    app.render();
                } else if !app.env.cfg.b("locked", false) {
                    let mut cur = POINT::default();
                    let _ = GetCursorPos(&mut cur);
                    let win = app.wins.iter().position(|h| *h == hwnd).unwrap_or(0);
                    app.drag = Some(Drag { cur0: cur, pos0: app.win_pos(win, app.wpx, app.hpx), win, moved: false });
                    let _ = SetCapture(hwnd);
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let _ = ReleaseCapture();
                if let Some((c, _, _, _, _)) = app.slider_drag.take() {
                    app.cards[c].drag_end(&mut app.env);
                    app.render();
                    return Some(LRESULT(0));
                }
                if let Some(d) = app.act_down.take() {
                    if app.hit(lp) == Some(d) && d.1 == 9100 {
                        let key = app.cards[d.0].key();
                        let name = if key.starts_with("phone") { app.cards[d.0].title().unwrap_or_else(|| shell::card_name(&key)) } else { shell::card_name(&key) };
                        app.env.cfg.v["show"][&key] = serde_json::json!(false);
                        app.card_hover = None;
                        app.undo = Some((key, name, Instant::now()));
                        app.save();
                        app.render(); // картка зникає одразу, а не з наступною секундою
                    } else if app.hit(lp) == Some(d) {
                        let key = app.cards[d.0].key();
                        if let Some(a) = actions::for_card(&key, &app.env).get((d.1 - 9000) as usize) {
                            app.env.log(&format!("дія {key}: {}", a.target));
                            shell::open_target(&a.target);
                            app.end_peek();
                        }
                    }
                    return Some(LRESULT(0));
                }
                if std::mem::take(&mut app.pending_menu) {
                    if app.run_menu(hwnd) {
                        PostQuitMessage(0);
                    }
                    return Some(LRESULT(0));
                }
                if app.cdrag.is_some() {
                    app.apply_drop();
                    app.render();
                }
                app.drag_end();
                Some(LRESULT(0))
            }
            // вихід із Windows: запис екрана треба встигнути завершити, тож просимо систему зачекати
            WM_QUERYENDSESSION => {
                if app.cards.iter().any(|c| c.key() == "rec" && c.busy()) {
                    let _ = windows::Win32::System::Shutdown::ShutdownBlockReasonCreate(hwnd, w!("Зберігаю запис екрана"));
                }
                Some(LRESULT(1))
            }
            WM_ENDSESSION => {
                if wp.0 != 0 {
                    for i in 0..app.cards.len() {
                        app.cards[i].shutdown(&app.env);
                    }
                }
                let _ = windows::Win32::System::Shutdown::ShutdownBlockReasonDestroy(hwnd);
                Some(LRESULT(0))
            }
            shell::WM_TRAY => {
                match (lp.0 & 0xFFFF) as u32 {
                    WM_LBUTTONUP => app.toggle_peek(),
                    WM_RBUTTONUP => {
                        if app.run_menu(hwnd) {
                            PostQuitMessage(0);
                        }
                        // меню активувало віджет і підняло його: повертаємо на місце, якщо підйом не просили
                        if app.peek.is_none() && !app.top && !app.pinned {
                            app.z(if app.desk_up { HWND_TOPMOST } else { HWND_BOTTOM });
                        }
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let mut pt = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 };
                let _ = ScreenToClient(hwnd, &mut pt);
                if let Some(c) = app.card_at(pt.x as f32, pt.y as f32) {
                    let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as i32;
                    app.cards[c].wheel(delta, &mut app.env);
                    app.env.now = Local::now();
                    app.render();
                }
                Some(LRESULT(0))
            }
            WM_RBUTTONUP => {
                if app.run_menu(hwnd) {
                    PostQuitMessage(0);
                }
                Some(LRESULT(0))
            }
            WM_NCHITTEST => Some(LRESULT(HTCLIENT as isize)),
            _ => None,
        }
    });
    match handled {
        Some(r) => r,
        None => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn main() {
    let born = Instant::now();
    let mut dx = 0i32;
    let mut top = false;
    let mut cfg_arg = None;
    let mut tv_cli = None;
    let mut test_alarm = None;
    // перевірка завантаженого оновлення (update::probe): назвати версію й вийти, без вікон
    if std::env::args().nth(1).as_deref() == Some("--version") {
        use std::io::Write;
        let _ = writeln!(std::io::stdout(), "{}", update::VERSION);
        return;
    }
    for a in std::env::args().skip(1) {
        if let Some(p) = a.strip_prefix("--tv-key=") {
            tv_cli = Some(p.to_string());
        } else if let Some(p) = a.strip_prefix("--test-alarm=") {
            test_alarm = Some(p.to_string());
        } else if let Some(p) = a.strip_prefix("--config=") {
            cfg_arg = Some(p.to_string());
        } else if a == "top" || a == "--top" {
            top = true;
        } else if let Ok(n) = a.trim_start_matches("--dx=").parse::<i32>() {
            dx = n;
        }
    }
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let dpi = GetDpiForSystem() as f32 / 96.0;
        let cfg_path = cfg::find_config(cfg_arg);
        let cfg = cfg::Cfg::load(&cfg_path);
        let root = cfg_path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        // службовий режим: --tv-key=KEY_MUTE[,N] надсилає клавішу телевізору, пише результат у tv-cli.txt поруч із конфігом і виходить
        if let Some(spec) = tv_cli {
            let (k, n) = spec.split_once(',').map(|(k, n)| (k.to_string(), n.parse().unwrap_or(1))).unwrap_or((spec.clone(), 1));
            let r = cards::tv::tv_keys(&cfg.s("tvIp", ""), &cards::tv::token_file(&root), &k, n, 150);
            let _ = std::fs::write(root.join("tv-cli.txt"), format!("{k} x{n}: {r:?}"));
            return;
        }
        // службовий режим: --test-alarm=beep|voice|файл.wav програє сигнал таймера за налаштуваннями (timerVoice, timerSay, timerSeconds) і виходить
        if let Some(mode) = test_alarm {
            let secs = cfg.i("timerSeconds", 8).clamp(2, 30) as u32;
            alarm::play(&mode, &cfg.s("timerVoice", ""), &cfg.s("timerSay", "Час вийшов"), secs, &root.join("sounds\\timer.wav"));
            std::thread::sleep(std::time::Duration::from_secs(if mode == "voice" { 8 } else { secs as u64 + 1 }));
            return;
        }
        let cache = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.join("cache"))).unwrap_or_else(|| "cache".into());
        let _ = std::fs::create_dir_all(&cache);
        let (tx, rx) = channel();

        let hinst = GetModuleHandleW(None).unwrap();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: w!("DesktopWidgetRs"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap(),
            ..Default::default()
        };
        RegisterClassExW(&wc);

        let mons = monitors();
        let main_mon = pick_mon(&mons, &cfg.s("monitor", ""));

        let mut wins = Vec::new();
        let mirror = cfg.b("mirror", false);
        let n_wins = if mirror { mons.len() } else { 1 };
        for _ in 0..n_wins {
            wins.push(make_win().unwrap());
        }
        let screen = GetDC(None);
        let memdc = CreateCompatibleDC(Some(screen));
        ReleaseDC(None, screen);

        let cfg_h = cfg.s("layout", "vertical").to_lowercase().starts_with('h');
        let env = Env { cfg, root, cache, tx, wake: wins[0].0 as isize, now: Local::now(), tick: 0, cfg_saved: false, toast: vec![], horiz: cfg_h, agenda: agenda::Agenda::new(), wx_sun: None };
        let cards = cards::build(&env);

        // порядок і колонки з placement (як у старому віджеті)
        let mut order: Vec<(usize, u8)> = Vec::new();
        let keys: Vec<String> = cards.iter().map(|c| c.key()).collect();
        for (col, side) in COL_NAMES.iter().enumerate() {
            for k in env.cfg.placement(side) {
                if let Some(i) = keys.iter().position(|x| *x == k) {
                    if !order.iter().any(|(j, _)| *j == i) {
                        order.push((i, col as u8));
                    }
                }
            }
        }
        for (i, c) in cards.iter().enumerate() {
            if !order.iter().any(|(j, _)| *j == i) {
                order.push((i, if c.title().is_some() { 1 } else { 0 }));
            }
        }

        let wa = mons[main_mon].wa;
        let (x, y) = start_anchor(&env.cfg, wa, dpi);
        let anchor = ((x - dx).max(wa.left), y);

        let mut app = App {
            env,
            cards,
            order,
            rx,
            cv: Cv::new(10, 10, dpi),
            dpi,
            fit: 1.0,
            wins: wins.clone(),
            mons,
            main_mon,
            mons_new: None,
            dx,
            anchor,
            memdc,
            bmp: HBITMAP::default(),
            bits: std::ptr::null_mut(),
            wpx: 0,
            hpx: 0,
            placed: vec![],
            hover: None,
            inside: false,
            refresh_until: None,
            sys_light: shell::system_light(),
            bar_open: false,
            ghost: false,
            spilled: vec![],
            pending_menu: false,
            last_sec: 99,
            frames: 0,
            asleep: vec![],
            base: vec![],
            base_key: vec![],
            part: None,
            born,
            top,
            stamp: None,
            upd: None,
            upd_next: None,
            upd_job: None,
            upd_ready: None,
            upd_now: false,
            upd_retry: None,
            bye: false,
            edit: false,
            edit_until: Instant::now(),
            panel_rc: None,
            panel_gone: None,
            demo: std::env::args().find_map(|a| a.strip_prefix("--hover=").map(|s| s.to_string())),
            help_at: None,
            card_hover: None,
            act_down: None,
            undo: None,
            peek: None,
            peek_ended: Instant::now() - std::time::Duration::from_secs(10),
            drag: None,
            cdrag: None,
            slider_drag: None,
            flash: None,
            desk_up: false,
            pinned: false,
        };
        app.do_tick();
        app.render();
        for hw in &wins {
            let _ = ShowWindow(*hw, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(*hw, Some(if app.top { HWND_TOPMOST } else { HWND_BOTTOM }), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
        app.render();
        app.stamp = shell::cfg_stamp(&app.env);
        if app.env.cfg.broken {
            app.env.toast.push(("Помилка в config.json".into(), CFG_BAD.into()));
        }
        update::cleanup();
        if update::just_updated(&app.env) {
            app.env.toast.push(("Віджет оновлено".into(), format!("Тепер працює версія {}", update::VERSION)));
        }
        shell::tray_add(wins[0], &app.env.root);
        if app.env.cfg.b("pinToDesktop", false) && !app.top {
            if let Some(ww) = shell::find_workerw() {
                for hw in &wins {
                    let st = GetWindowLongW(*hw, GWL_STYLE) as u32;
                    SetWindowLongW(*hw, GWL_STYLE, ((st & !WS_POPUP.0) | WS_CHILD.0) as i32);
                    let _ = SetParent(*hw, Some(ww));
                }
                app.pinned = true;
                app.render();
            }
        }
        let startup = app.born.elapsed().as_secs_f32() * 1000.0;
        app.env.log(&format!("start: first frame in {startup:.0} ms, config {}", app.env.cfg.path.display()));
        APP.with(|c| *c.borrow_mut() = Some(app));
        SetTimer(Some(wins[0]), 1, 50, None);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        shell::tray_remove(wins[0]);
        let wins = APP.with(|c| c.borrow().as_ref().map(|a| a.wins.clone())).unwrap_or(wins); // набір міг змінитись разом із моніторами
        for hw in &wins {
            let _ = ShowWindow(*hw, SW_HIDE);
        }
        // запис екрана треба завершити, інакше прихований ffmpeg писав би далі без віджета
        APP.with(|c| {
            if let Some(app) = c.borrow_mut().as_mut() {
                for i in 0..app.cards.len() {
                    app.cards[i].shutdown(&app.env);
                }
            }
        });
    }
}
