// arXiv: останні статті з вибраних категорій, по одній каруселлю (назва, автор, категорія, дата).
// Клік відкриває статтю, колесо гортає, точки - вибір. API export.arxiv.org (без ключа).
// config.json: "arxiv": ["gr-qc", "hep-th"] (без цього ключа картки немає), "arxivMax" (5), "arxivMinutes" (30), "arxivSeconds" (12).
use crate::card::*;
use crate::gfx::*;
use chrono::{DateTime, Local};

struct Paper {
    title: String,
    author: String,
    cat: String,
    date: String,
    link: String,
}

pub struct Arxiv {
    next: Option<DateTime<Local>>,
    adv: Option<DateTime<Local>>,
    items: Vec<Paper>,
    idx: usize,
    hover: bool,
    cats: String,
}

impl Arxiv {
    pub fn new() -> Arxiv {
        Arxiv { next: None, adv: None, items: vec![], idx: 0, hover: false, cats: String::new() }
    }
}

fn tag<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    let a = s.find(&format!("<{name}>"))? + name.len() + 2;
    let b = s[a..].find(&format!("</{name}>"))? + a;
    Some(&s[a..b])
}

fn unesc(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").replace("&amp;", "&").replace("&quot;", "\"").replace("&#39;", "'").replace("&lt;", "<").replace("&gt;", ">")
}

fn parse(xml: &str) -> Vec<Paper> {
    let mut out = Vec::new();
    for e in xml.split("<entry>").skip(1) {
        let Some(title) = tag(e, "title").map(unesc) else { continue };
        let id = tag(e, "id").unwrap_or("").trim().replace("http://", "https://");
        let link = match id.rfind('v') {
            Some(i) if id[i + 1..].chars().all(|c| c.is_ascii_digit()) && i + 1 < id.len() => id[..i].to_string(),
            _ => id,
        };
        let date = tag(e, "published").and_then(|d| d.get(..10)).map(|d| format!("{}.{}", &d[8..10], &d[5..7])).unwrap_or_default();
        let names: Vec<String> = e.split("<author>").skip(1).filter_map(|a| tag(a, "name").map(unesc)).collect();
        let surname = |n: &str| n.split_whitespace().last().unwrap_or(n).to_string();
        let author = match names.len() {
            0 => String::new(),
            1 => surname(&names[0]),
            2 => format!("{}, {}", surname(&names[0]), surname(&names[1])),
            _ => format!("{} та ін.", surname(&names[0])),
        };
        let cat = e.find("primary_category").and_then(|i| e[i..].find("term=\"").map(|j| i + j + 6)).and_then(|i| e[i..].split('"').next()).unwrap_or("").to_string();
        out.push(Paper { title, author, cat, date, link });
    }
    out
}

impl Card for Arxiv {
    fn key(&self) -> String {
        "arxiv".into()
    }
    fn title(&self) -> Option<String> {
        Some(format!("arXiv · {}{}", self.cats, if self.items.len() > 1 { format!(" · {}/{}", self.idx + 1, self.items.len()) } else { String::new() }))
    }
    fn visible(&self) -> bool {
        !self.items.is_empty()
    }
    fn refresh(&mut self) {
        self.next = None;
    }
    fn tick(&mut self, env: &mut Env) {
        if self.next.map_or(true, |n| env.now >= n) {
            self.next = Some(env.now + chrono::Duration::minutes(env.cfg.i("arxivMinutes", 30).max(10)));
            let cats = env.cfg.strs("arxiv");
            self.cats = cats.join(", ");
            if cats.is_empty() {
                // без категорій у конфігу картки немає
                self.items.clear();
            } else {
                let q = cats.iter().map(|c| format!("cat:{c}")).collect::<Vec<_>>().join("+OR+");
                let n = env.cfg.i("arxivMax", 5).clamp(1, 15);
                env.fetch("arxiv|feed", &format!("https://export.arxiv.org/api/query?search_query={q}&sortBy=submittedDate&sortOrder=descending&max_results={n}"), vec![]);
            }
        }
        let n = self.items.len();
        if n > 1 && !self.hover && self.adv.map_or(true, |a| env.now >= a) {
            self.idx = (self.idx + 1) % n;
            self.adv = Some(env.now + chrono::Duration::seconds(env.cfg.i("arxivSeconds", 12).max(4)));
        }
    }
    fn data(&mut self, _sub: &str, res: Result<String, String>, env: &mut Env) {
        let Ok(xml) = res else {
            self.next = Some(env.now + chrono::Duration::seconds(180));
            return;
        };
        let items = parse(&xml);
        if items.is_empty() {
            return;
        }
        if items.len() != self.items.len() || items[0].link != self.items[0].link {
            self.idx = 0;
        }
        self.items = items;
    }
    fn click(&mut self, id: i32, env: &mut Env) {
        if id == 0 {
            if let Some(p) = self.items.get(self.idx) {
                crate::shell::open_target(&p.link);
            }
        } else {
            self.idx = (id - 1) as usize % self.items.len().max(1);
            self.adv = Some(env.now + chrono::Duration::seconds(30));
        }
    }
    fn wheel(&mut self, delta: i32, env: &mut Env) {
        let n = self.items.len();
        if n > 1 {
            self.idx = if delta > 0 { (self.idx + n - 1) % n } else { (self.idx + 1) % n };
            self.adv = Some(env.now + chrono::Duration::seconds(30));
        }
    }
    fn content(&mut self, cv: &mut Cv, w: f32, _env: &Env) -> f32 {
        const LINES: f32 = 5.0;
        let tt = T::new(10.5).semi().wrap();
        let meta = T::new(9.5).c("#B4C4D4").trim();
        let th = cv.line_h(&tt) * LINES;
        let dots_h = if self.items.len() > 1 { 12.0 } else { 0.0 };
        let total = th + 3.0 + 2.0 * cv.line_h(&meta) + dots_h;
        if cv.dry {
            return total;
        }
        let Some(p) = self.items.get(self.idx) else { return total };
        self.hover = cv.hov(0);
        // назва в межах п'яти рядків: надто довгу скорочуємо по словах
        let mut title = p.title.clone();
        if cv.measure(&tt, &title, w).1 > th + 0.5 {
            let mut words: Vec<&str> = p.title.split(' ').collect();
            while words.len() > 1 {
                words.pop();
                title = format!("{}…", words.join(" "));
                if cv.measure(&tt, &title, w).1 <= th + 0.5 {
                    break;
                }
            }
        }
        cv.text(&tt, &title, 0.0, 0.0, w);
        let info2 = [p.cat.as_str(), p.date.as_str()].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" · ");
        cv.text(&meta, &p.author, 0.0, th + 3.0, w);
        cv.text(&meta, &info2, 0.0, th + 3.0 + cv.line_h(&meta), w);
        cv.hit(0.0, 0.0, w, th + 3.0 + 2.0 * cv.line_h(&meta), 0);
        if dots_h > 0.0 {
            let n = self.items.len();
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
