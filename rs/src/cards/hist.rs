// Наука цього дня: uk.wikipedia onthisday, відбір за науковими словами й професіями; текст міняється кожні 25 с,
// висота тексту стала (за найдовшим фрагментом, максимум 6 рядків), щоб картка не стрибала
use crate::card::*;
use crate::gfx::*;
use chrono::{DateTime, Local};
use fancy_regex::Regex;
use serde_json::Value;

const SCI_EV: &str = r"(?i)(?<![а-яіїєґ])(?:науков|вчен|фізик|хімік|астроном|біолог|математик|телескоп|космі|космос|ракет|супутник|зонд|планет|комет|нобел|експеримент|лаборатор|вакцин|реактор|комп.ютер|інтернет|квантов|днк|мікроскоп|винахід|винайш|теорі[яюї]|гіпотез|консорціум|протокол|процесор|лазер|електрон|атомн|ядерн|радіоактив|антибіотик|відкрив|відкрит[тоі] .{0,40}(?:елемент|закон|частинк|планет|зір|комет|галактик|вірус|бактері))";
const SCI_PERSON: &str = r"(?i)(?<![а-яіїєґ])(?:фізик|фізико|хімік|астроном|біолог|математик|винахідник|вчений|науковець|природознавець|інженер|електротехнік|лікар|геолог|космонавт|астронавт|генетик|програміст|кібернетик|ботанік|зоолог|палеонтолог|мікробіолог|дослідник|хірург|біохімік|геофізик|метеоролог|механік|нобелівськ|фізіолог|анатом|імунолог|вірусолог|винахідниця)";

const MONTHS_GEN: [&str; 12] = ["січня", "лютого", "березня", "квітня", "травня", "червня", "липня", "серпня", "вересня", "жовтня", "листопада", "грудня"];

struct Item {
    head: String,
    short: String,
}

pub struct Hist {
    items: Vec<Item>,
    idx: usize,
    next: Option<DateTime<Local>>,
    title: String,
    empty: bool,
}

impl Hist {
    pub fn new() -> Hist {
        Hist { items: vec![], idx: 0, next: None, title: "Наука цього дня".into(), empty: false }
    }
}

impl Card for Hist {
    fn key(&self) -> String {
        "hist".into()
    }
    fn title(&self) -> Option<String> {
        Some(self.title.clone())
    }
    fn refresh(&mut self) {
        self.next = None;
    }
    fn tick(&mut self, env: &mut Env) {
        if self.next.map_or(true, |n| env.now >= n) {
            let tomorrow = (env.now.date_naive() + chrono::Duration::days(1)).and_hms_opt(0, 1, 0).unwrap();
            self.next = Local.from_local_datetime(&tomorrow).single();
            use chrono::{Datelike, TimeZone};
            env.fetch("hist|", &format!("https://uk.wikipedia.org/api/rest_v1/feed/onthisday/all/{:02}/{:02}", env.now.month(), env.now.day()), vec![]);
        } else if env.tick % 25 == 0 && !self.items.is_empty() {
            self.idx = (self.idx + 1) % self.items.len();
        }
    }
    fn data(&mut self, _sub: &str, res: Result<String, String>, env: &mut Env) {
        use chrono::Datelike;
        let Ok(t) = res else {
            self.next = Some(env.now + chrono::Duration::seconds(60));
            return;
        };
        let Ok(j) = serde_json::from_str::<Value>(&t) else { return };
        let (Ok(re_ev), Ok(re_pr)) = (Regex::new(SCI_EV), Regex::new(SCI_PERSON)) else { return };
        let mut items = Vec::new();
        for (kind, label) in [("events", "подія"), ("births", "народився"), ("deaths", "помер")] {
            for e in j[kind].as_array().cloned().unwrap_or_default() {
                let tx = e["text"].as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
                let desc: String = e["pages"].as_array().map(|p| p.iter().filter_map(|x| x["description"].as_str()).collect::<Vec<_>>().join(" ")).unwrap_or_default();
                let ok = if kind == "events" { re_ev.is_match(&tx).unwrap_or(false) } else { re_pr.is_match(&desc).unwrap_or(false) || re_pr.is_match(&tx).unwrap_or(false) };
                if !ok {
                    continue;
                }
                let mut sh = tx.clone();
                if sh.chars().count() > 240 {
                    let cut: String = sh.chars().take(240).collect();
                    let cut = match cut.rfind(' ') {
                        Some(p) if cut[..p].chars().count() > 150 => cut[..p].to_string(),
                        _ => cut,
                    };
                    sh = format!("{}…", cut.trim_end_matches([',', ';', ' ']));
                }
                let year = e["year"].as_i64().map(|y| y.to_string()).unwrap_or_default();
                items.push(Item { head: format!("{year} · {label}"), short: sh });
            }
        }
        items.truncate(16);
        self.empty = items.is_empty();
        self.items = items;
        self.idx = 0;
        self.title = format!("Наука цього дня · {} {}", env.now.day(), MONTHS_GEN[env.now.month0() as usize]);
    }
    fn content(&mut self, cv: &mut Cv, w: f32, _env: &Env) -> f32 {
        let yt = T::new(12.0).semi().c("#FFB547");
        let tt = T::new(10.0).wrap();
        let lh = cv.line_h(&tt);
        // висота тексту: найдовший фрагмент, не більше 6 рядків
        let mut mh = lh;
        for it in &self.items {
            mh = mh.max(cv.measure(&tt, &it.short, w).1);
        }
        if self.items.is_empty() {
            mh = mh.max(cv.measure(&tt, "На цю дату в науці нічого відомого не знайшлось.", w).1);
        }
        let th = mh.min(lh * 6.0);
        let total = cv.line_h(&yt) + th;
        if cv.dry {
            return total;
        }
        if let Some(it) = self.items.get(self.idx) {
            cv.text(&yt, &it.head, 0.0, 0.0, w);
            // обрізаємо до 6 рядків з трикрапкою на останньому
            let (_, h) = cv.measure(&tt, &it.short, w);
            if h > th + 0.5 {
                let mut s = it.short.clone();
                while cv.measure(&tt, &format!("{s}…"), w).1 > th + 0.5 && !s.is_empty() {
                    let cut = s.rfind(' ').unwrap_or(s.len().saturating_sub(1));
                    s.truncate(cut);
                }
                cv.text(&tt, &format!("{s}…"), 0.0, cv.line_h(&yt), w);
            } else {
                cv.text(&tt, &it.short, 0.0, cv.line_h(&yt), w);
            }
        } else if self.empty {
            cv.text(&tt, "На цю дату в науці нічого відомого не знайшлось.", 0.0, cv.line_h(&yt), w);
        }
        total
    }
}
