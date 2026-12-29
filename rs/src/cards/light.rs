// Наявність світла: кружок-циферблат на 24 години (графік Baskerville42/outage-data-ua) + стан із Telegram-каналу
use crate::card::*;
use crate::gfx::*;
use chrono::{DateTime, Duration, Local, TimeZone, Timelike};
use fancy_regex::Regex;
use serde_json::Value;
use std::time::Instant;
use windows::Win32::System::Power::*;

/// період пульсування перед відключенням, с
const PULSE_SEC: f32 = 3.0;

/// Регіони з Baskerville42/outage-data-ua: (slug для config.json/URL, українська назва для налаштувань, коротка назва на картці)
pub const REGIONS: [(&str, &str, &str); 21] = [
    ("kyiv", "м. Київ", "Київ"),
    ("kyiv-region", "Київська область", "Київщина"),
    ("cherkasy", "Черкаська область", "Черкащина"),
    ("chernihiv", "Чернігівська область", "Чернігівщина"),
    ("chernivtsi", "Чернівецька область", "Буковина"),
    ("dnipro", "Дніпропетровська область", "Дніпро"),
    ("ivano-frankivsk", "Івано-Франківська область", "Прикарпаття"),
    ("kharkiv", "Харківська область", "Харківщина"),
    ("khmelnytskyi", "Хмельницька область", "Хмельниччина"),
    ("kirovohrad", "Кіровоградська область", "Кіровоградщина"),
    ("lviv", "Львівська область", "Львівщина"),
    ("mykolaiv", "Миколаївська область", "Миколаївщина"),
    ("odesa", "Одеська область", "Одеса"),
    ("poltava", "Полтавська область", "Полтавщина"),
    ("rivne", "Рівненська область", "Рівненщина"),
    ("sumy", "Сумська область", "Сумщина"),
    ("ternopil", "Тернопільська область", "Тернопільщина"),
    ("volyn", "Волинська область", "Волинь"),
    ("zakarpattia", "Закарпатська область", "Закарпаття"),
    ("zaporizhzhia", "Запорізька область", "Запоріжжя"),
    ("zhytomyr", "Житомирська область", "Житомирщина"),
];

pub fn region_label(slug: &str) -> String {
    let s = slug.trim();
    REGIONS.iter().find(|r| r.0.eq_ignore_ascii_case(s)).map_or_else(|| s.to_string(), |r| r.1.to_string())
}

pub fn region_slug(val: &str) -> String {
    let s = val.trim();
    let low = s.to_lowercase();
    REGIONS
        .iter()
        .find(|r| r.0.eq_ignore_ascii_case(s) || r.1.to_lowercase() == low || r.2.to_lowercase() == low)
        .map_or_else(|| s.to_string(), |r| r.0.to_string())
}

fn region_short(val: &str) -> String {
    let s = val.trim();
    let low = s.to_lowercase();
    REGIONS
        .iter()
        .find(|r| r.0.eq_ignore_ascii_case(s) || r.1.to_lowercase() == low || r.2.to_lowercase() == low)
        .map_or_else(|| s.to_string(), |r| r.2.to_string())
}

struct View {
    segs: [&'static str; 48],
    idx: usize,
    state: String,
    state_col: &'static str,
    big: String,
    big15: bool,
    next: String,
    info: String,
    warn: u8,
    ang: f32,
}

/// Стан із Telegram-каналу
#[derive(Clone)]
struct Real {
    state: String, // on/off/mb
    since: String, // з котрої години
    at: Option<DateTime<Local>>, // коли надійшло повідомлення
}

impl Real {
    /// Канал пише лише про зміни, тож тиша - це нормально, але не вічно: «немає» довше доби або «є» довше тижня
    /// означає, що канал замовк. Тоді знову діє графік
    fn fresh(&self, now: DateTime<Local>) -> bool {
        self.at.map_or(true, |t| now - t < if self.state == "on" { Duration::days(7) } else { Duration::hours(24) })
    }
}

pub struct Light {
    data: Option<Value>,
    real: Option<Real>,
    next_data: Option<DateTime<Local>>,
    next_ch: Option<DateTime<Local>>,
    view: View,
    soon: Option<Instant>, // до відключення лишилось не більше lightBlinkMin хв: з якого моменту пульсуємо
    drawn_at: Instant,
    rang: Option<DateTime<Local>>, // про яке відключення вже попередили звуком
    ring: Option<DateTime<Local>>, // час відключення, про яке треба попередити зараз
}

/// Чи дозволено звук о цій годині: «8-22» - з 8:00 до 21:59, «22-6» - через північ; порожньо чи нерозбірливо - завжди
fn hour_ok(range: &str, h: u32) -> bool {
    let p = range.split_once('-').and_then(|(a, b)| Some((a.trim().parse::<u32>().ok()?, b.trim().parse::<u32>().ok()?)));
    match p {
        Some((a, b)) if a < b => h >= a && h < b,
        Some((a, b)) if a > b => h >= a || h < b,
        _ => true,
    }
}

fn col_of(s: &str) -> &'static str {
    match s {
        "on" => "#47C97A",
        "off" => "#FF5A4D",
        "mb" => "#FFB547",
        _ => "#3A4654",
    }
}

fn html_decode(s: &str) -> String {
    let mut out = s.replace("&nbsp;", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'");
    if let Ok(re) = Regex::new(r"&#(x?)([0-9a-fA-F]+);") {
        let src = out.clone();
        let mut res = String::new();
        let mut last = 0;
        for m in re.captures_iter(&src).flatten() {
            let all = m.get(0).unwrap();
            res.push_str(&src[last..all.start()]);
            let n = u32::from_str_radix(&m[2], if &m[1] == "x" { 16 } else { 10 }).ok().and_then(char::from_u32);
            match n {
                Some(c) => res.push(c),
                None => res.push_str(all.as_str()),
            }
            last = all.end();
        }
        res.push_str(&src[last..]);
        out = res;
    }
    out.replace("&amp;", "&")
}

fn when(s: &str) -> Option<DateTime<Local>> {
    DateTime::parse_from_rfc3339(s).ok().map(|t| t.with_timezone(&Local))
}

fn read_channel(html: &str) -> Option<Real> {
    let re_msg = Regex::new(r#"(?s)<div class="tgme_widget_message_text[^>]*>(.*?)</div>(?:(?!tgme_widget_message_text).)*?<time datetime="([^"]+)""#).ok()?;
    let re_tag = Regex::new(r"<[^>]+>").ok()?;
    let re_off = Regex::new(r"(?i)світло\s+(зникло|вимкнул(?:ось|ося|и)|відключил(?:ось|ося|и))|^\s*\u{1F534}").ok()?;
    let re_on = Regex::new(r"(?i)увімкнул(?:ось|ося|и)\s+світло|світло\s+(з.явилос[яь]|увімкнул(?:ось|ося|и)|повернул(?:ось|ося|и))|^\s*\u{1F7E2}").ok()?;
    let re_tm = Regex::new(r"(\d{1,2}:\d{2})").ok()?;
    let mut last = None;
    for m in re_msg.captures_iter(html).flatten() {
        let raw = re_tag.replace_all(&m[1], " ");
        let tx = html_decode(&raw.split_whitespace().collect::<Vec<_>>().join(" "));
        let st = if re_off.is_match(&tx).unwrap_or(false) {
            "off"
        } else if re_on.is_match(&tx).unwrap_or(false) {
            "on"
        } else {
            continue;
        };
        if let Ok(Some(t)) = re_tm.captures(&tx) {
            last = Some(Real { state: st.into(), since: t[1].into(), at: when(&m[2]) });
        }
    }
    last
}

/// Відрізки без світла за добу: (з якої півгодини, по яку, стан off або mb)
fn outages(segs: &[&'static str; 48]) -> Vec<(usize, usize, &'static str)> {
    let mut out: Vec<(usize, usize, &'static str)> = vec![];
    for (i, s) in segs.iter().enumerate().filter(|(_, s)| matches!(**s, "off" | "mb")) {
        match out.last_mut() {
            Some(l) if l.1 == i && l.2 == *s => l.1 = i + 1,
            _ => out.push((i, i + 1, s)),
        }
    }
    out
}

/// Тривалість у півгодинах: «4 год», «2 год 30 хв», «30 хв»
fn dur(n: usize) -> String {
    match (n / 2, n % 2) {
        (0, _) => "30 хв".into(),
        (h, 0) => format!("{h} год"),
        (h, _) => format!("{h} год 30 хв"),
    }
}

/// Доба в панелі подробиць: заголовок, смуга 0-24, скільки без світла і список відрізків. now - поточна година дробом (None - завтра)
fn day_block(cv: &mut Cv, x: f32, y: f32, w: f32, title: &str, segs: &[&'static str; 48], now: Option<f32>) -> f32 {
    let (y_bar, h_bar, row) = (20.0f32, 20.0f32, 19.0f32);
    let y_sum = y_bar + h_bar + 17.0;
    let list = outages(segs);
    let total = y_sum + 16.0 + list.len() as f32 * row;
    if cv.dry {
        return total;
    }
    cv.text(&T::new(11.0).semi().c("#F2F5F8"), title, x, y, w);
    let px = |slot: f32| x + w * slot / 48.0;
    let cut = now.map_or(0.0, |h| h * 2.0);
    let dim = |s: &str, past: bool| {
        let mut c = hex(col_of(s));
        if past {
            c[3] = (c[3] as f32 * 0.4) as u8;
        }
        c
    };
    let mut a = 0usize;
    while a < 48 {
        let b = (a..48).find(|&k| segs[k] != segs[a]).unwrap_or(48);
        // відрізок, у якому ми зараз, ділиться на минулу (бляклу) і майбутню частини
        let mid = cut.clamp(a as f32, b as f32);
        for (p, q, past) in [(a as f32, mid, true), (mid, b as f32, false)] {
            if q - p > 0.001 {
                let (l, r) = (if p == 0.0 { 6.0 } else { 0.0 }, if q == 48.0 { 6.0 } else { 0.0 });
                cv.rect4(px(p), y + y_bar, px(q) - px(p), h_bar, [l, r, r, l], dim(segs[a], past));
            }
        }
        a = b;
    }
    let light = std::mem::replace(&mut cv.recolor, false); // поділки темні в обох темах
    for h in 1..24 {
        cv.rect(px(h as f32 * 2.0) - 0.4, y + y_bar, 0.8, h_bar, 0.0, hex(if h % 6 == 0 { "#70000000" } else { "#28000000" }));
    }
    cv.recolor = light;
    if now.is_some() {
        cv.rect(px(cut) - 1.25, y + y_bar - 2.0, 2.5, h_bar + 4.0, 1.25, hex("#FFFFFF"));
    }
    let t = T::new(8.5).c("#9FB6CC");
    for h in (0..=24).step_by(3) {
        let c = px(h as f32 * 2.0);
        let y = y + y_bar + h_bar + 2.0;
        match h {
            0 => cv.text(&t, "0", x, y, 20.0),
            24 => cv.text(&t.clone().right(), "24", x + w - 20.0, y, 20.0),
            _ => cv.text(&t.clone().center(), &h.to_string(), c - 10.0, y, 20.0),
        };
    }
    let sum = |st: &str| list.iter().filter(|l| l.2 == st).map(|l| l.1 - l.0).sum::<usize>();
    let head = match (sum("off"), sum("mb")) {
        (0, 0) => "Відключень немає".to_string(),
        (n, 0) => format!("Без світла: {}", dur(n)),
        (0, m) => format!("Можливі відключення: {}", dur(m)),
        (n, m) => format!("Без світла: {}, можливо ще {}", dur(n), dur(m)),
    };
    cv.text(&T::new(10.0).semi().c("#F2F5F8"), &head, x, y + y_sum, w);
    let hm = |i: usize| format!("{:02}:{:02}", i / 2, i % 2 * 30);
    for (k, (a, b, s)) in list.iter().enumerate() {
        let ry = y + y_sum + 17.0 + k as f32 * row;
        let past = cut >= *b as f32;
        let cur = now.is_some() && !past && cut >= *a as f32;
        if cur {
            // відключення, яке триває зараз: обводка й легкий фон
            let mut c = hex(col_of(s));
            cv.rect_line(x + 0.5, ry - 1.0, w - 1.0, row - 1.0, 5.0, c, 1.0);
            c[3] = 40;
            cv.rect(x + 0.5, ry - 1.0, w - 1.0, row - 1.0, 5.0, c);
        }
        let k = if past { 0.55 } else { 1.0 };
        cv.circle(x + 8.0, ry + 7.5, 3.5, dim(s, past));
        let (tt, span) = (T::new(11.0).semi().c("#F2F5F8").op(k), format!("{} – {}", hm(*a), hm(*b)));
        cv.text(&tt, &span, x + 18.0, ry, w - 18.0);
        // тривалість - лише якщо не налізе на години (віджет в один стовпець вузький)
        let td = T::new(9.5).c(if cur { "#DDE7F0" } else { "#9FB6CC" }).op(k).right();
        let room = w - 6.0 - 18.0 - cv.width(&tt, &span) - 6.0;
        let long = dur(b - a);
        let opts = if *s == "mb" { vec![format!("можливо · {long}"), "можливо".into()] } else { vec![long] };
        if let Some(d) = opts.iter().find(|d| cv.width(&td, d) <= room) {
            cv.text(&td, d, x, ry + 1.0, w - 6.0);
        }
    }
    total
}

/// Початок доби: сьогодні (0), завтра (1)
fn day_start(now: DateTime<Local>, n: i64) -> DateTime<Local> {
    Local.from_local_datetime(&(now.date_naive() + Duration::days(n)).and_hms_opt(0, 0, 0).unwrap()).earliest().unwrap_or(now + Duration::days(n))
}

impl Light {
    pub fn new(env: &Env) -> Light {
        let rd = |n: &str| std::fs::read_to_string(env.cache.join(n)).or_else(|_| std::fs::read_to_string(env.root.join(n))).ok().map(|t| t.trim_start_matches('\u{feff}').to_string());
        let data = rd("last-light.json").and_then(|t| serde_json::from_str::<Value>(&t).ok()).map(|j| j["fact"]["data"].clone());
        let real = if !env.cfg.s("lightChannel", "").is_empty() {
            rd("last-light-real.json").and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|j| Some(Real { state: j["state"].as_str()?.into(), since: j["since"].as_str()?.into(), at: j["at"].as_str().and_then(when) }))
        } else {
            None
        };
        let mut l = Light {
            data: data.filter(|d| !d.is_null()),
            real,
            next_data: None,
            next_ch: None,
            view: View { segs: ["na"; 48], idx: 0, state: "Світло…".into(), state_col: "#F2F5F8", big: String::new(), big15: true, next: String::new(), info: String::new(), warn: 0, ang: 0.0 },
            soon: None,
            drawn_at: Instant::now(),
            rang: None,
            ring: None,
        };
        l.recalc(env);
        l
    }

    fn slots(&self, env: &Env, day: DateTime<Local>) -> Option<[&'static str; 48]> {
        let data = self.data.as_ref()?;
        let day_start = day.timestamp().to_string();
        let q = data.get(&day_start)?.get(format!("GPV{}", env.cfg.s("lightQueue", "")))?;
        let mut res = ["na"; 48];
        for h in 1..=24usize {
            let v = q.get(h.to_string()).and_then(|x| x.as_str()).unwrap_or("");
            let pair = match v {
                "yes" => ("on", "on"),
                "no" => ("off", "off"),
                "maybe" => ("mb", "mb"),
                "first" => ("off", "on"),
                "second" => ("on", "off"),
                "mfirst" => ("mb", "on"),
                "msecond" => ("on", "mb"),
                _ => ("na", "na"),
            };
            res[2 * (h - 1)] = pair.0;
            res[2 * (h - 1) + 1] = pair.1;
        }
        Some(res)
    }

    fn recalc(&mut self, env: &Env) {
        let now = env.now;
        let was_soon = self.soon.take();
        let (d0, d1) = (day_start(now, 0), day_start(now, 1));
        let mins = now.hour() as f64 * 60.0 + now.minute() as f64 + now.second() as f64 / 60.0;
        self.view.ang = (mins / 1440.0 * 2.0 * std::f64::consts::PI) as f32;
        let bat_note = unsafe {
            let mut sps = SYSTEM_POWER_STATUS::default();
            if GetSystemPowerStatus(&mut sps).is_ok() && sps.BatteryFlag & 128 == 0 && sps.BatteryFlag != 255 && sps.ACLineStatus == 0 {
                " · ПК на батареї"
            } else {
                ""
            }
        };
        let region = env.cfg.s("lightRegion", "");
        let rn = region_short(&region);
        let who = format!("{} · {}", env.cfg.s("lightQueue", ""), rn);
        let real = if !env.cfg.s("lightChannel", "").is_empty() { self.real.clone().filter(|r| r.fresh(now)) } else { None };
        let st_text = |s: &str| match s {
            "on" => "Світло є",
            "off" => "Світла немає",
            "mb" => "Можливе відключення",
            _ => "Немає даних",
        };
        let today = self.slots_for(env, d0);
        let v_idx;
        let Some(today) = today else {
            let v = &mut self.view;
            v.segs = ["na"; 48];
            v.idx = 0;
            v.warn = match &real {
                Some(r) if r.state == "off" => 2,
                Some(r) if r.state == "mb" => 1,
                _ => 0,
            };
            if let Some(Real { state: s, since, .. }) = &real {
                v.state = st_text(s).into();
                v.state_col = col_of(s);
                v.big = format!("з {since}");
                v.big15 = true;
                v.next = String::new();
                v.info = format!("{who} · стан із каналу{bat_note}");
            } else {
                v.state = "Немає даних".into();
                v.state_col = "#8A97A6";
                v.big = String::new();
                v.next = String::new();
                v.info = if self.data.is_some() { format!("Для черги {} на сьогодні графіка немає", env.cfg.s("lightQueue", "")) } else { "Графік ще не завантажено".into() };
            }
            return;
        };
        let tom = self.slots_for(env, d1);
        let mut all: Vec<&'static str> = today.to_vec();
        if let Some(t) = tom {
            all.extend(t.iter());
        }
        let idx = ((now.hour() * 60 + now.minute()) / 30) as usize;
        v_idx = idx;
        let cur = today[idx];
        let es: &str = real.as_ref().map(|r| r.state.as_str()).unwrap_or(cur);
        let (mut big, mut small, mut end_i): (String, String, Option<usize>) = (String::new(), String::new(), None);
        if es == "on" {
            for i in idx + 1..all.len() {
                if all[i] == "off" && all[i - 1] != "off" {
                    end_i = Some(i);
                    break;
                }
            }
            if end_i.is_none() {
                big = "без відключень".into();
                small = "до кінця доби".into();
            }
        } else if es == "off" {
            if real.is_some() && cur == "on" {
                big = format!("з {}", real.as_ref().unwrap().since);
                small = "поза графіком".into();
            } else {
                for i in idx + 1..all.len() {
                    if all[i] == "on" {
                        end_i = Some(i);
                        break;
                    }
                }
                if end_i.is_none() {
                    big = "до кінця доби".into();
                    small = "далі за графіком".into();
                }
            }
        } else {
            for i in idx + 1..all.len() {
                if all[i] != "mb" {
                    end_i = Some(i);
                    break;
                }
            }
            if end_i.is_none() && es == "mb" {
                big = "до кінця доби".into();
                small = "далі за графіком".into();
            }
        }
        if let Some(e) = end_i {
            let at = d0 + Duration::minutes(30 * e as i64);
            let m = (at - now).num_milliseconds() as f64 / 60000.0;
            // світло ще є (або «можливе»), а наступний відрізок - відключення, до якого лишилось не більше lightBlinkMin хв (0 - вимкнено)
            if es != "off" && all[e] == "off" && m > 0.0 && m <= env.cfg.f("lightBlinkMin", 5.0) {
                self.soon = was_soon.or_else(|| Some(Instant::now()));
            }
            if es != "off" && all[e] == "off" && m > 0.0 && m <= env.cfg.f("lightSoundMin", 5.0) && self.rang != Some(at) {
                self.ring = Some(at);
            }
            let sp = fmt_span(m).unwrap_or_else(|| if m < 1.0 { "менше хвилини".into() } else { String::new() });
            big = format!("до {}", at.format("%H:%M"));
            small = if sp.is_empty() { String::new() } else { format!("ще {sp}") };
            if e >= 48 {
                small = format!("завтра {small}").trim().to_string();
            }
        }
        let v = &mut self.view;
        v.warn = if es == "off" { 2 } else if es == "mb" { 1 } else { 0 };
        v.big15 = big.starts_with("до ") && big.chars().nth(3).map_or(false, |c| c.is_ascii_digit()) || big.starts_with("з ") && big.chars().nth(2).map_or(false, |c| c.is_ascii_digit());
        v.state = st_text(es).into();
        v.state_col = col_of(es);
        v.big = big;
        v.next = small;
        v.info = format!("{who}{}{bat_note}", if real.is_some() { " · стан із каналу" } else { " · за графіком" });
        v.segs = today;
        v.idx = v_idx;
    }

    fn slots_for(&self, env: &Env, d: DateTime<Local>) -> Option<[&'static str; 48]> {
        self.slots(env, d)
    }
}

/// Звук попередження: гудок 3 с, голос або свій .wav (голос той самий, що в таймера)
pub fn ring(env: &Env, mode: &str) {
    env.log(&format!("light sound: {mode}"));
    crate::alarm::play(mode, &env.cfg.s("timerVoice", ""), &env.cfg.s("lightSay", "Увага! Скоро вимкнуть світло"), 3, &env.root.join("sounds\\light.wav"));
}

impl Card for Light {
    fn key(&self) -> String {
        "light".into()
    }
    fn chrome(&self) -> Chrome {
        Chrome { pad: [0.0, 6.0, 0.0, 4.0], ..Default::default() }
    }
    fn warn(&self) -> u8 {
        self.view.warn
    }
    fn pulse(&self) -> Option<f32> {
        self.soon.map(|t| 0.5 - 0.5 * (t.elapsed().as_secs_f32() / PULSE_SEC * std::f32::consts::TAU).cos())
    }
    /// під час пульсування ~10 кадрів на секунду, і перемальовується лише ця картка
    fn dirty(&mut self) -> bool {
        self.soon.is_some() && self.drawn_at.elapsed().as_millis() >= 90
    }
    fn refresh(&mut self) {
        self.next_data = None;
        self.next_ch = None;
    }
    fn tick(&mut self, env: &mut Env) {
        if self.next_ch.map_or(true, |n| env.now >= n) {
            self.next_ch = Some(env.now + Duration::seconds(env.cfg.i("lightChannelSeconds", 60).max(20)));
            let ch = env.cfg.s("lightChannel", "");
            if !ch.is_empty() {
                env.fetch("light|ch", &format!("https://t.me/s/{ch}"), vec![]);
            }
        }
        if self.next_data.map_or(true, |n| env.now >= n) {
            self.next_data = Some(env.now + Duration::minutes(env.cfg.i("lightMinutes", 30).max(5)));
            env.fetch("light|data", &format!("https://raw.githubusercontent.com/Baskerville42/outage-data-ua/main/data/{}.json", region_slug(&env.cfg.s("lightRegion", "kyiv-region"))), vec![]);
        }
        self.recalc(env);
        if let Some(at) = self.ring.take() {
            // один раз на кожне відключення; навіть якщо звук вимкнено чи зараз тихі години
            self.rang = Some(at);
            let mode = env.cfg.s("lightSound", "off");
            if !matches!(mode.to_lowercase().as_str(), "off" | "none" | "") && hour_ok(&env.cfg.s("lightSoundHours", "8-22"), env.now.hour()) {
                ring(env, &mode);
                env.toast.push(("Скоро вимкнуть світло".into(), format!("За графіком о {}", at.format("%H:%M"))));
            }
        }
    }
    fn data(&mut self, sub: &str, res: Result<String, String>, env: &mut Env) {
        match (sub, res) {
            ("data", Ok(t)) => match serde_json::from_str::<Value>(&t) {
                Ok(j) => {
                    let _ = std::fs::write(env.cache.join("last-light.json"), &t);
                    self.data = Some(j["fact"]["data"].clone());
                    self.recalc(env);
                }
                Err(e) => env.log(&format!("light parse: {e}")),
            },
            ("ch", Ok(t)) => {
                if let Some(r) = read_channel(&t) {
                    let _ = std::fs::write(env.cache.join("last-light-real.json"), serde_json::json!({ "state": r.state, "since": r.since, "at": r.at.map(|t| t.to_rfc3339()) }).to_string());
                    self.real = Some(r);
                    self.recalc(env);
                }
            }
            (s, Err(e)) => {
                env.log(&format!("light fetch {s}: {e}"));
                let n = Some(env.now + Duration::seconds(60));
                if s == "data" {
                    self.next_data = n;
                } else {
                    self.next_ch = n;
                }
            }
            _ => {}
        }
    }
    /// Графік на сьогодні й, коли вже відомий, на завтра
    fn details(&self, cv: &mut Cv, w: f32, env: &Env) -> f32 {
        let day = |n: i64| {
            let d = day_start(env.now, n);
            let segs = self.slots_for(env, d).filter(|s| s.iter().any(|x| *x != "na"))?;
            Some((format!("{} · {}, {}", if n == 0 { "Сьогодні" } else { "Завтра" }, DAYS[weekday_idx(&d)], d.format("%d.%m")), segs))
        };
        let now = sod(&env.now) as f32 / 3600.0;
        let blocks: Vec<_> = [(day(0), Some(now)), (day(1), None)].into_iter().filter_map(|(d, n)| d.map(|d| (d.0, d.1, n))).collect();
        let side = w >= 430.0 && blocks.len() == 2;
        let bw = if side { (w - 20.0) / 2.0 } else { w };
        let (mut y, mut total) = (0.0f32, 0.0f32);
        for (i, (title, segs, now)) in blocks.iter().enumerate() {
            if side {
                total = total.max(day_block(cv, i as f32 * (bw + 20.0), 0.0, bw, title, segs, *now));
            } else {
                if i > 0 {
                    y += 10.0;
                    cv.rect(0.0, y - 6.0, w, 1.0, 0.0, hex("#30FFFFFF"));
                }
                y += day_block(cv, 0.0, y, bw, title, segs, *now);
                total = y;
            }
        }
        total
    }
    fn content(&mut self, cv: &mut Cv, w: f32, _env: &Env) -> f32 {
        let v = &self.view;
        let ts = T::new(9.0).semi().c(v.state_col).center().wrap();
        let tb = T::new(if v.big15 { 15.0 } else { 11.0 }).semi().c("#F2F5F8").center().wrap();
        let tn = T::new(8.5).op(0.85).center().wrap();
        let ti = T::new(9.5).op(0.7).center().wrap();
        let mh = |t: &T, s: &str, mw: f32| if s.is_empty() { 0.0 } else { cv.measure(t, s, mw).1 };
        let (hs, hb, hn) = (mh(&ts, &v.state, 70.0), mh(&tb, &v.big, 72.0), mh(&tn, &v.next, 76.0));
        let info_h = if v.info.is_empty() { 0.0 } else { cv.measure(&ti, &v.info, w - 12.0).1 };
        let total = 120.0 + 2.0 + info_h;
        if cv.dry {
            return total;
        }
        self.drawn_at = Instant::now();
        let ox = (w - 120.0) / 2.0;
        for i in 0..48 {
            let a1 = (i as f32 * 7.5 + 0.6).to_radians();
            let a2 = ((i + 1) as f32 * 7.5 - 0.6).to_radians();
            let pts: Vec<(f32, f32)> = [(57.0, a1), (57.0, a2), (47.0, a2), (47.0, a1)].iter().map(|(r, a)| (ox + 60.0 + r * a.sin(), 60.0 - r * a.cos())).collect();
            let mut c = hex(col_of(v.segs[i]));
            if i < v.idx {
                c[3] = (c[3] as f32 * 0.4) as u8;
            }
            cv.poly_fill(&pts, c);
        }
        let lt = T::new(8.5).op(0.75).center();
        for hh in [0, 6, 12, 18] {
            let a = hh as f32 / 24.0 * 2.0 * std::f32::consts::PI;
            cv.text(&lt, &hh.to_string(), ox + 60.0 + 40.0 * a.sin() - 8.0, 60.0 - 40.0 * a.cos() - 7.0, 16.0);
        }
        // вміст у центрі: Margin top -2, висота = сума блоків
        let sh = hs + 1.0 + hb + hn;
        let y0 = (120.0 - sh) / 2.0 - 1.0;
        if hs > 0.0 {
            cv.text(&ts, &v.state, ox + (120.0 - 70.0) / 2.0, y0, 70.0);
        }
        if hb > 0.0 {
            cv.text(&tb, &v.big, ox + (120.0 - 72.0) / 2.0, y0 + hs + 1.0, 72.0);
        }
        if hn > 0.0 {
            cv.text(&tn, &v.next, ox + (120.0 - 76.0) / 2.0, y0 + hs + 1.0 + hb, 76.0);
        }
        let (dx, dy) = (ox + 60.0 + 52.0 * v.ang.sin(), 60.0 - 52.0 * v.ang.cos());
        cv.circle(dx, dy, 3.5, hex("#FFFFFF"));
        cv.circle_line(dx, dy, 3.5, hex("#1B2733"), 1.0);
        cv.text(&ti, &v.info, 6.0, 122.0, w - 12.0);
        total
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn channel_state_expires() {
        let msg = |t: &str, at: &str| format!(r#"<div class="tgme_widget_message_text js-message_text" dir="auto">{t}</div><div class="f"><time datetime="{at}" class="time">10:39</time></div>"#);
        let r = super::read_channel(&(msg("🟢 10:39 Світло з'явилося", "2026-12-20T08:39:00+00:00") + &msg("🔴 15:42 Світло зникло", "2026-12-21T13:42:28+00:00") + &msg("Реклама", "2026-12-22T00:00:00+00:00"))).unwrap();
        assert_eq!((r.state.as_str(), r.since.as_str()), ("off", "15:42"));
        let h = |n| r.at.unwrap() + chrono::Duration::hours(n);
        assert!(r.fresh(h(12)) && !r.fresh(h(25)));
        let on = super::Real { state: "on".into(), ..r.clone() };
        assert!(on.fresh(h(100)) && !on.fresh(h(200)));
    }

    #[test]
    fn outage_list() {
        let mut s = ["on"; 48];
        s[2..10].fill("off");
        s[10..11].fill("mb");
        s[43..].fill("off");
        let l = super::outages(&s);
        assert_eq!(l, vec![(2, 10, "off"), (10, 11, "mb"), (43, 48, "off")]);
        assert_eq!((super::dur(8), super::dur(5), super::dur(1)), ("4 год".into(), "2 год 30 хв".into(), "30 хв".to_string()));
    }

    #[test]
    fn quiet_hours() {
        let h = |r: &str| (0..24).filter(|h| super::hour_ok(r, *h)).count();
        assert_eq!((h("8-22"), h("22-6"), h(""), h("abc"), h("0-24")), (14, 8, 24, 24, 24));
        assert!(!super::hour_ok("8-22", 22) && super::hour_ok("8-22", 8) && super::hour_ok("22-6", 23) && !super::hour_ok("22-6", 6));
    }
}
