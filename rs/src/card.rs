// Спільне для карток: середовище (конфіг, час, мережа), трейт Card, допоміжні функції форматування.
use crate::cfg::Cfg;
use crate::gfx::*;
use chrono::{DateTime, Datelike, Local, Timelike};
use std::path::PathBuf;
use std::sync::mpsc::Sender;

pub struct Msg {
    pub key: String, // "картка|підключ"
    pub res: Result<String, String>,
    pub bin: Vec<u8>,
}

pub struct Env {
    pub cfg: Cfg,
    pub root: PathBuf,  // тека з config.json (там же events.txt, кеші старого віджета)
    pub cache: PathBuf, // власний кеш Rust-версії
    pub tx: Sender<Msg>,
    pub wake: isize, // HWND головного вікна для PostMessage
    pub now: DateTime<Local>,
    pub tick: u64,
    pub cfg_saved: bool, // картка сама записала config.json: головний цикл оновить штамп і не перезапускатиметься
    pub toast: Vec<(String, String)>, // (заголовок, текст) для повідомлень у треї (поки лише в лог)
    pub horiz: bool,                  // горизонтальний режим (layout: horizontal)
    pub agenda: crate::agenda::Agenda, // події для календаря й картки дати
    pub wx_sun: Option<WxSun>,        // схід/захід із прогнозу погоди (для картки «Місяць і день»)
}

#[derive(Clone, Debug)]
pub struct WxSun {
    pub sunrise: Vec<chrono::NaiveDateTime>,
    pub sunset: Vec<chrono::NaiveDateTime>,
}

pub fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(20)).user_agent("DesktopWidget/1.0").build()
}

pub fn agent_t(secs: u64) -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(secs)).user_agent("DesktopWidget/1.0").build()
}

impl Env {
    pub fn log(&self, m: &str) {
        let line = format!("{} {}\n", Local::now().format("%Y-%m-%dT%H:%M:%S"), m);
        let _ = std::fs::OpenOptions::new().create(true).append(true).open(self.cache.join("widget.log")).and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
    }
    /// Фонове завантаження URL; результат надійде в Card::data з тим самим key
    pub fn fetch(&self, key: &str, url: &str, headers: Vec<(String, String)>) {
        let (key, url, tx, wake) = (key.to_string(), url.to_string(), self.tx.clone(), self.wake);
        std::thread::spawn(move || {
            let mut rq = agent().get(&url);
            for (k, v) in &headers {
                rq = rq.set(k, v);
            }
            let res = match rq.call() {
                Ok(r) => r.into_string().map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            let _ = tx.send(Msg { key, res, bin: vec![] });
            crate::wake(wake);
        });
    }
    /// Завантаження бінарних даних (картинки); у Card::data_bin
    pub fn fetch_bin(&self, key: &str, url: &str) {
        let (key, url, tx, wake) = (key.to_string(), url.to_string(), self.tx.clone(), self.wake);
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let res = match agent().get(&url).call() {
                Ok(r) => std::io::Read::read_to_end(&mut r.into_reader(), &mut buf).map(|_| String::new()).map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            let _ = tx.send(Msg { key, res, bin: buf });
            crate::wake(wake);
        });
    }
    /// Довільна фонова робота
    pub fn spawn<F: FnOnce() -> Result<String, String> + Send + 'static>(&self, key: &str, f: F) {
        let (key, tx, wake) = (key.to_string(), self.tx.clone(), self.wake);
        std::thread::spawn(move || {
            let res = f();
            let _ = tx.send(Msg { key, res, bin: vec![] });
            crate::wake(wake);
        });
    }
}

/// Єдина палітра станів: норма / увага / тривога
#[allow(dead_code)]
pub const OK: &str = "#47C97A";
pub const WARN: &str = "#FFB547";
pub const BAD: &str = "#FF5A4D";

/// Рівень стану за порогами: 0 норма, 1 увага (≥ warn), 2 тривога (≥ bad)
pub fn level(v: f64, warn: f64, bad: f64) -> u8 {
    if v >= bad { 2 } else if v >= warn { 1 } else { 0 }
}

/// Колір рівня з єдиної палітри; None - звичайний колір картки
pub fn lcol(l: u8) -> Option<&'static str> {
    match l {
        2 => Some(BAD),
        1 => Some(WARN),
        _ => None,
    }
}

pub struct Chrome {
    pub pad: [f32; 4], // ліво, верх, право, низ
    pub bg: Option<Col>,
    pub border: f32,
    pub plain: bool, // без фону й рамки (картка дати малює себе сама)
}

impl Default for Chrome {
    fn default() -> Self {
        Chrome { pad: [8.0, 6.0, 8.0, 6.0], bg: None, border: 1.0, plain: false }
    }
}

pub trait Card {
    fn key(&self) -> String;
    /// Заголовок (для додаткових карток); None - без заголовка
    fn title(&self) -> Option<String> {
        None
    }
    fn chrome(&self) -> Chrome {
        Chrome::default()
    }
    fn visible(&self) -> bool {
        true
    }
    /// підкоряється світлій темі (годинник і дата мають власні фіксовані кольори)
    fn themed(&self) -> bool {
        true
    }
    /// у горизонтальному режимі картка завширшки в дві одиниці
    fn wide(&self, _env: &Env) -> bool {
        false
    }
    /// вміст по центру, якщо картку розтягнуто по висоті
    fn vcenter(&self) -> bool {
        false
    }
    /// 0 - звичайна рамка, 1 - жовта, 2 - червона
    fn warn(&self) -> u8 {
        0
    }
    /// М'яке пульсування рамки (0..1), коли скоро щось станеться; None - немає
    fn pulse(&self) -> Option<f32> {
        None
    }
    /// триває робота, яку не можна обривати автоматичним перезапуском (запис екрана)
    fn busy(&self) -> bool {
        false
    }
    /// тихе автооновлення має почекати: перезапуск обірвав би роботу або щось забув (таймер, скачування, запис)
    fn hold(&self) -> bool {
        self.busy()
    }
    /// картку приховали: зупинити фонові потоки; tick() не викликається, доки її не покажуть знову
    fn sleep(&mut self) {}
    /// віджет закривається: завершити розпочате (може трохи зачекати)
    fn shutdown(&mut self, _env: &Env) {}
    /// Вміст у локальних координатах (0,0 - ліво-верх області вмісту), w - ширина; повертає висоту
    fn content(&mut self, cv: &mut Cv, w: f32, env: &Env) -> f32;
    /// Подробиці для панелі при наведенні: малює від (0,0) завширшки w і повертає висоту; 0 - показувати нічого.
    /// За cv.dry лише рахує висоту. Кліків тут немає: панель зникає, щойно курсор залишає картку
    fn details(&self, _cv: &mut Cv, _w: f32, _env: &Env) -> f32 {
        0.0
    }
    /// Панель подробиць - наче сусідня картка: того самого розміру, упритул збоку, без власного фону й рамки (висота - у cv.fill_h)
    fn details_twin(&self) -> bool {
        false
    }
    fn tick(&mut self, _env: &mut Env) {}
    /// «Оновити все»: наступне опитування - негайно
    fn refresh(&mut self) {}
    fn data(&mut self, _sub: &str, _res: Result<String, String>, _env: &mut Env) {}
    fn data_bin(&mut self, _sub: &str, _bytes: Vec<u8>, _env: &mut Env) {}
    fn click(&mut self, _id: i32, _env: &mut Env) {}
    /// якщо id належить повзунку, повертає діапазон (min_id, max_id) для плавного перетягування
    fn slider_range(&self, _id: i32) -> Option<(i32, i32)> {
        None
    }
    /// завершення перетягування повзунка
    fn drag_end(&mut self, _env: &mut Env) {}
    fn wheel(&mut self, _delta: i32, _env: &mut Env) {}
    /// чи змінився стан із часу останнього малювання (щоб не перемальовувати даремно)
    fn dirty(&mut self) -> bool {
        false
    }
}

// ---------------------------------------------------------------- допоміжні

pub const DAYS: [&str; 7] = ["неділя", "понеділок", "вівторок", "середа", "четвер", "пʼятниця", "субота"];
pub const DAYS_SHORT: [&str; 7] = ["Нд", "Пн", "Вт", "Ср", "Чт", "Пт", "Сб"];
pub const MONTHS: [&str; 12] = ["січень", "лютий", "березень", "квітень", "травень", "червень", "липень", "серпень", "вересень", "жовтень", "листопад", "грудень"];

pub const MONTHS_GEN: [&str; 12] = ["січня", "лютого", "березня", "квітня", "травня", "червня", "липня", "серпня", "вересня", "жовтня", "листопада", "грудня"];

pub fn cap(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

pub fn month_name(m: u32) -> String {
    cap(MONTHS[(m as usize + 11) % 12])
}

pub fn weekday_idx(d: &DateTime<Local>) -> usize {
    d.weekday().num_days_from_sunday() as usize
}

pub fn sod(d: &DateTime<Local>) -> u32 {
    d.hour() * 3600 + d.minute() * 60 + d.second()
}

/// Format-Span: "H год MM хв"
pub fn fmt_span(mins: f64) -> Option<String> {
    if !(1.0..=6000.0).contains(&mins) {
        return None;
    }
    let m = mins.round() as i64;
    Some(format!("{} год {:02} хв", m / 60, m % 60))
}

/// Число в українському форматі (кома), з заданою кількістю знаків; trim = прибрати зайві нулі ("0.#")
pub fn num(v: f64, dec: usize, trim: bool) -> String {
    let mut s = format!("{:.*}", dec, v);
    if trim && s.contains('.') {
        s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    s.replace('.', ",")
}

pub fn group(v: f64) -> String {
    let n = v.round() as i64;
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('\u{a0}');
        }
        out.push(ch);
    }
    if n < 0 {
        format!("-{out}")
    } else {
        out
    }
}

pub fn jv_f(v: &serde_json::Value) -> Option<f64> {
    match v {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) => s.parse().ok(),
        _ => None,
    }
}
