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
mod settings;
mod shell;
mod panel;
mod procview;
mod tips;
mod layouts;
mod update;
mod drag;
mod menu;
mod overlays;
mod place;
mod render;
mod updating;
mod wndproc;

use card::*;
use wndproc::wndproc;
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
    hotkey_done: bool,                   // гарячу клавішу зареєстровано (або відмовились)
    preview: Option<(cfg::Cfg, isize)>,  // вигляд, який приміряють у вікні налаштувань, і те вікно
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
        self.sync_hotkey();
        // вікно налаштувань зникло без прощання (знятий процес)
        if self.preview.as_ref().map_or(false, |p| !unsafe { IsWindow(Some(HWND(p.1 as *mut core::ffi::c_void))) }.as_bool()) {
            self.end_preview();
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

    /// Реєструє гарячу клавішу. Після перезапуску стара копія ще мить її тримає, тому пробуємо кілька секунд
    fn sync_hotkey(&mut self) {
        if self.hotkey_done {
            return;
        }
        let name = self.env.cfg.s("hotkey", shell::HOTKEY_DEFAULT);
        let Some((mods, vk)) = shell::parse_hotkey(&name) else {
            self.hotkey_done = true;
            return;
        };
        // 0x4000 = MOD_NOREPEAT: утримана клавіша не блимає віджетом
        if unsafe { RegisterHotKey(Some(self.wins[0]), 1, HOT_KEY_MODIFIERS(mods | 0x4000), vk) }.is_ok() {
            self.hotkey_done = true;
        } else if self.env.tick >= 8 {
            self.hotkey_done = true;
            self.env.log(&format!("hotkey {name} зайнята"));
            if self.env.cfg.get("hotkey").is_some() {
                self.env.toast.push(("Гаряча клавіша зайнята".into(), format!("{name} вже використовує інша програма; змініть її в «Налаштуваннях»")));
            }
        }
    }

    /// Конфіг, за яким малюємо: під час примірки - з вибраними у вікні налаштувань кольорами
    fn look(&self) -> &cfg::Cfg {
        self.preview.as_ref().map_or(&self.env.cfg, |p| &p.0)
    }

    fn set_preview(&mut self, json: &[u8], dlg: isize) {
        let Ok(j) = serde_json::from_slice::<serde_json::Value>(json) else { return };
        let same = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        if j["path"].as_str().map_or(true, |p| same(std::path::Path::new(p)) != same(&self.env.cfg.path)) {
            return; // це вікно іншої копії віджета
        }
        if j["off"] == serde_json::json!(true) {
            return self.end_preview();
        }
        let mut c = cfg::Cfg { v: self.env.cfg.v.clone(), path: self.env.cfg.path.clone(), broken: true };
        for k in ["theme", "themeColors", "glassAlpha"] {
            c.v[k] = j[k].clone();
        }
        self.preview = Some((c, dlg));
        // піднімаємо одразу під вікно налаштувань, щоб зміни було видно
        self.z(HWND(dlg as *mut core::ffi::c_void));
        self.render();
    }

    fn end_preview(&mut self) {
        if self.preview.take().is_some() {
            self.z(if self.top || self.desk_up { HWND_TOPMOST } else { HWND_BOTTOM });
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
            if self.peek.is_none() && self.preview.is_none() && self.env.tick % 10 == 0 && !self.desk_up && self.wins.iter().any(|h| shell::has_visible_below(*h)) {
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

fn main() {
    let born = Instant::now();
    let mut dx = 0i32;
    let mut top = false;
    let mut cfg_arg = None;
    let mut tv_cli = None;
    let mut test_alarm = None;
    let mut only_settings = false;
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
        } else if a == "--settings" {
            only_settings = true;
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
        // --settings: лише вікно налаштувань; запущений віджет сам помітить зміну config.json
        if only_settings {
            if let Err(e) = settings::run(&cfg_path) {
                MessageBoxW(None, &windows::core::HSTRING::from(e), w!("Desktop Widget"), MB_OK | MB_ICONWARNING);
            }
            return;
        }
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
            hotkey_done: false,
            preview: None,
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
