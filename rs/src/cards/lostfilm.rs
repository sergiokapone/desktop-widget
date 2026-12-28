// LostFilm: нові серії за останній день каруселлю - постер, назва, сезон/серія. Клік відкриває серію, колесо гортає, точки - вибір.
// RSS https://www.lostfilm.tv/rss.xml (без ключа). config.json: "lostfilm": ["Severance", ...] - лише ці серіали (порожньо = усі),
// "lostfilmMinutes" (15), "lostfilmSeconds" (8, пауза між слайдами), "lostfilmMax" (8).
use crate::card::*;
use crate::gfx::*;
use chrono::{DateTime, Local, NaiveDate};
use std::collections::HashMap;
use tiny_skia as sk;

struct Item {
    name: String,   // оригінальна назва (з дужок), інакше повна
    se: String,     // "2 сезон · 3 серія" або "Фільм"
    ep: String,     // назва серії
    link: String,
    poster: String, // шлях картинки
    date: NaiveDate,
}

pub struct LostFilm {
    next: Option<DateTime<Local>>,
    adv: Option<DateTime<Local>>,
    sel: Vec<Item>,
    idx: usize,
    imgs: HashMap<String, sk::Pixmap>,
    hover: bool,
    day: Option<NaiveDate>,
}

impl LostFilm {
    pub fn new() -> LostFilm {
        LostFilm { next: None, adv: None, sel: vec![], idx: 0, imgs: HashMap::new(), hover: false, day: None }
    }
}

fn tag<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    let a = s.find(&format!("<{name}>"))? + name.len() + 2;
    let b = s[a..].find(&format!("</{name}>"))? + a;
    Some(s[a..b].trim())
}

fn unesc(s: &str) -> String {
    s.replace("&amp;", "&").replace("&quot;", "\"").replace("&#039;", "'").replace("&lt;", "<").replace("&gt;", ">")
}

fn se_text(se: &str) -> String {
    let b = se.as_bytes();
    if b.first() == Some(&b'S') {
        if let Some((s, e)) = se[1..].split_once('E') {
            if let (Ok(s), Ok(e)) = (s.parse::<u32>(), e.parse::<u32>()) {
                return format!("{s} сезон · {e} серія");
            }
        }
    }
    if se == "Фильм" {
        return "Фільм".into();
    }
    se.to_string()
}

/// "Черный снег (Black Snow). Призрак. (S02E03)" -> (Black Snow, "2 сезон · 3 серія", "Призрак")
fn parse_title(t: &str) -> (String, String, String) {
    let t = t.trim();
    let (head, se) = match t.rfind(" (") {
        Some(i) if t.ends_with(')') => (&t[..i], &t[i + 2..t.len() - 1]),
        _ => (t, ""),
    };
    let (name, ep) = match (head.find('('), head.find(')')) {
        (Some(a), Some(b)) if a < b => (head[a + 1..b].to_string(), head[b + 1..].trim_start_matches(['.', ' ']).trim_end_matches('.').to_string()),
        _ => match head.split_once(". ") {
            Some((n, e)) => (n.to_string(), e.trim_end_matches('.').to_string()),
            None => (head.trim_end_matches('.').to_string(), String::new()),
        },
    };
    // «3 серия» як назва серії дублює номер - прибираємо
    let ep = if ep.chars().next().map_or(false, |c| c.is_ascii_digit()) && ep.ends_with("серия") { String::new() } else { ep };
    (name, se_text(se), ep)
}

fn parse(xml: &str, filter: &[String]) -> Vec<Item> {
    let mut out = Vec::new();
    for chunk in xml.split("<item>").skip(1) {
        let Some(title) = tag(chunk, "title").map(unesc) else { continue };
        let Some(date) = tag(chunk, "pubDate").and_then(|d| DateTime::parse_from_rfc2822(d).ok()).map(|d| d.with_timezone(&Local).date_naive()) else { continue };
        let link = tag(chunk, "link").unwrap_or("").to_string();
        let poster = chunk.find("src=\"").and_then(|i| chunk[i + 5..].split('"').next()).unwrap_or("").to_string();
        if !filter.is_empty() {
            let lo = title.to_lowercase();
            if !filter.iter().any(|f| lo.contains(&f.to_lowercase())) {
                continue;
            }
        }
        let (name, se, ep) = parse_title(&title);
        out.push(Item { name, se, ep, link, poster, date });
    }
    out
}

impl Card for LostFilm {
    fn key(&self) -> String {
        "lostfilm".into()
    }
    fn title(&self) -> Option<String> {
        let when = match self.day {
            Some(d) => {
                let today = Local::now().date_naive();
                if d == today {
                    "сьогодні".to_string()
                } else if d == today - chrono::Duration::days(1) {
                    "вчора".to_string()
                } else {
                    d.format("%d.%m").to_string()
                }
            }
            None => String::new(),
        };
        Some(format!("LostFilm · {when}{}", if self.sel.len() > 1 { format!(" · {}/{}", self.idx + 1, self.sel.len()) } else { String::new() }))
    }
    fn visible(&self) -> bool {
        !self.sel.is_empty()
    }
    fn refresh(&mut self) {
        self.next = None;
    }
    fn tick(&mut self, env: &mut Env) {
        if self.next.map_or(true, |n| env.now >= n) {
            self.next = Some(env.now + chrono::Duration::minutes(env.cfg.i("lostfilmMinutes", 15).max(5)));
            env.fetch("lostfilm|rss", "https://www.lostfilm.tv/rss.xml", vec![("User-Agent".into(), "Mozilla/5.0".into())]);
        }
        let n = self.sel.len();
        if n > 1 && !self.hover && self.adv.map_or(true, |a| env.now >= a) {
            self.idx = (self.idx + 1) % n;
            self.adv = Some(env.now + chrono::Duration::seconds(env.cfg.i("lostfilmSeconds", 8).max(3)));
        }
    }
    fn data(&mut self, _sub: &str, res: Result<String, String>, env: &mut Env) {
        let Ok(xml) = res else {
            self.next = Some(env.now + chrono::Duration::seconds(120));
            return;
        };
        let all = parse(&xml, &env.cfg.strs("lostfilm"));
        // найновіша доба з випусків (сьогодні, а якщо нічого - попередня)
        let day = all.iter().map(|i| i.date).max();
        let mut sel: Vec<Item> = all.into_iter().filter(|i| Some(i.date) == day).collect();
        sel.truncate(env.cfg.i("lostfilmMax", 8).clamp(1, 20) as usize);
        for it in &sel {
            if !it.poster.is_empty() && !self.imgs.contains_key(&it.poster) {
                env.fetch_bin(&format!("lostfilm|img{}", it.poster), &format!("https://www.lostfilm.tv{}", it.poster));
            }
        }
        self.imgs.retain(|p, _| sel.iter().any(|i| i.poster == *p)); // кожен постер - кілька МБ у пам'яті
        if self.sel.len() != sel.len() || self.day != day {
            self.idx = 0;
        }
        self.idx = self.idx.min(sel.len().saturating_sub(1));
        self.sel = sel;
        self.day = day;
    }
    fn data_bin(&mut self, sub: &str, bytes: Vec<u8>, _env: &mut Env) {
        if let (Some(p), Some(img)) = (sub.strip_prefix("img"), jpeg_to_pixmap(&bytes)) {
            self.imgs.insert(p.to_string(), img);
        }
    }
    fn click(&mut self, id: i32, env: &mut Env) {
        if id == 0 {
            if let Some(it) = self.sel.get(self.idx) {
                crate::shell::open_target(it.link.trim());
            }
        } else {
            self.idx = (id - 1) as usize % self.sel.len().max(1);
            self.adv = Some(env.now + chrono::Duration::seconds(20));
        }
    }
    fn wheel(&mut self, delta: i32, env: &mut Env) {
        let n = self.sel.len();
        if n > 1 {
            self.idx = if delta > 0 { (self.idx + n - 1) % n } else { (self.idx + 1) % n };
            self.adv = Some(env.now + chrono::Duration::seconds(20));
        }
    }
    fn content(&mut self, cv: &mut Cv, w: f32, _env: &Env) -> f32 {
        let nm = T::new(11.0).semi().trim();
        let inf = T::new(9.5).c("#B4C4D4").trim();
        let ph = (w * 0.6).round(); // постер 240x144
        let text_h = cv.line_h(&nm) + cv.line_h(&inf);
        let dots_h = if self.sel.len() > 1 { 12.0 } else { 0.0 };
        let total = ph + 4.0 + text_h + dots_h;
        if cv.dry {
            return total;
        }
        let Some(it) = self.sel.get(self.idx) else { return total };
        self.hover = cv.hov(0);
        match self.imgs.get(&it.poster) {
            Some(img) => cv.image(img, 0.0, 0.0, w, ph, 6.0),
            None => cv.rect(0.0, 0.0, w, ph, 6.0, hex("#2A3846")),
        }
        let mut y = ph + 4.0;
        cv.text(&nm, &it.name, 0.0, y, w);
        y += cv.line_h(&nm);
        let info = if it.ep.is_empty() { it.se.clone() } else { format!("{} · {}", it.se, it.ep) };
        cv.text(&inf, &info, 0.0, y, w);
        cv.hit(0.0, 0.0, w, ph + 4.0 + text_h, 0);
        if dots_h > 0.0 {
            let n = self.sel.len();
            let step = (w / n as f32).min(10.0);
            let x0 = (w - step * (n - 1) as f32) / 2.0;
            for i in 0..n {
                let (cx, cy) = (x0 + step * i as f32, total - 4.0);
                let on = i == self.idx;
                if on {
                    cv.rect(cx - 5.0, cy - 2.5, 10.0, 5.0, 2.5, hex("#5AA9FF"));
                } else {
                    cv.circle(cx, cy, 2.0, hex("#7E91A5"));
                }
                cv.hit(cx - step / 2.0, total - 10.0, step, 10.0, 1 + i as i32);
            }
        }
        total
    }
}
