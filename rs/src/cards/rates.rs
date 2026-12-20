// Курс НБУ (bank.gov.ua): валюти й дорогоцінні метали (за грам), зміна відносно попереднього дня
use crate::card::*;
use crate::gfx::*;
use chrono::{DateTime, Local, NaiveDate};
use serde_json::Value;

struct Row {
    name: String,
    rate: String,
    delta: Option<(String, bool)>, // текст, зросло?
}

pub struct Rates {
    next: Option<DateTime<Local>>,
    rows: Vec<Row>,
    title: String,
}

impl Rates {
    pub fn new() -> Rates {
        Rates { next: None, rows: vec![], title: "Курс НБУ".into() }
    }
}

fn find<'a>(arr: &'a [Value], cc: &str) -> Option<&'a Value> {
    arr.iter().find(|x| x.get("cc").and_then(|c| c.as_str()) == Some(cc))
}

impl Card for Rates {
    fn key(&self) -> String {
        "rates".into()
    }
    fn title(&self) -> Option<String> {
        Some(self.title.clone())
    }
    fn refresh(&mut self) {
        self.next = None;
    }
    fn tick(&mut self, env: &mut Env) {
        if self.next.map_or(true, |n| env.now >= n) {
            self.next = Some(env.now + chrono::Duration::minutes(env.cfg.i("ratesMinutes", 60).max(10)));
            env.spawn("rates|", || {
                let a = crate::card::agent().get("https://bank.gov.ua/NBUStatService/v1/statdirectory/exchange?json").call().map_err(|e| e.to_string())?.into_string().map_err(|e| e.to_string())?;
                let mut cur: Value = serde_json::from_str(&a).map_err(|e| e.to_string())?;
                // НБУ публікує курс на наступний робочий день наперед (у неділю вже є курс на понеділок);
                // показуємо курс, чинний СЬОГОДНІ, а не завтрашній
                let today = chrono::Local::now().date_naive();
                let pub_date = cur[0]["exchangedate"].as_str().and_then(|s| NaiveDate::parse_from_str(s, "%d.%m.%Y").ok());
                if pub_date.map_or(false, |d| d > today) {
                    let url = format!("https://bank.gov.ua/NBUStatService/v1/statdirectory/exchange?json&date={}", today.format("%Y%m%d"));
                    if let Some(v) = crate::card::agent().get(&url).call().ok().and_then(|r| r.into_string().ok()).and_then(|s| serde_json::from_str::<Value>(&s).ok()).filter(|v| v.as_array().map_or(false, |a| !a.is_empty())) {
                        cur = v;
                    }
                }
                // історія попередніх днів (нові першими): для стрілки зміни кожна валюта/метал шукає
                // найближчий день зі своїм іншим курсом (вихідні й свята курс не змінюють)
                let mut hist: Vec<Value> = Vec::new();
                if let Some(mut d) = cur[0]["exchangedate"].as_str().and_then(|s| NaiveDate::parse_from_str(s, "%d.%m.%Y").ok()) {
                    for _ in 0..10 {
                        d -= chrono::Duration::days(1);
                        let url = format!("https://bank.gov.ua/NBUStatService/v1/statdirectory/exchange?json&date={}", d.format("%Y%m%d"));
                        let Some(p) = crate::card::agent().get(&url).call().ok().and_then(|r| r.into_string().ok()).and_then(|s| serde_json::from_str::<Value>(&s).ok()).filter(|v| v.as_array().map_or(false, |a| !a.is_empty())) else { break };
                        hist.push(p);
                        // досить, коли кожна позиція вже має день з іншим курсом
                        let all = cur.as_array().map_or(true, |ca| ca.iter().all(|c| hist.iter().any(|h| h.as_array().and_then(|ha| find(ha, c["cc"].as_str().unwrap_or(""))).map_or(false, |x| jv_f(&x["rate"]) != jv_f(&c["rate"])))));
                        if all { break }
                    }
                }
                Ok(serde_json::json!({ "cur": cur, "hist": hist }).to_string())
            });
        }
    }
    fn data(&mut self, _sub: &str, res: Result<String, String>, env: &mut Env) {
        let Ok(t) = res else {
            self.next = Some(env.now + chrono::Duration::seconds(60));
            return;
        };
        let Ok(o) = serde_json::from_str::<Value>(&t) else { return };
        let cur = o["cur"].as_array().cloned().unwrap_or_default();
        let hist: Vec<Vec<Value>> = o["hist"].as_array().map(|h| h.iter().map(|x| x.as_array().cloned().unwrap_or_default()).collect()).unwrap_or_default();
        self.rows.clear();
        let (mut date, mut any_metal) = (String::new(), false);
        for cc in env.cfg.strs("rates") {
            let Some(c) = find(&cur, &cc) else { continue };
            date = c["exchangedate"].as_str().unwrap_or("").chars().take(5).collect();
            let metal = match cc.as_str() {
                "XAU" => Some("Au"),
                "XAG" => Some("Ag"),
                "XPT" => Some("Pt"),
                "XPD" => Some("Pd"),
                _ => None,
            };
            let k = if metal.is_some() { 1.0 / 31.1035 } else { 1.0 };
            let rate = jv_f(&c["rate"]).unwrap_or(0.0) * k;
            let txt = if metal.is_some() && rate < 100.0 {
                num(rate, 1, false)
            } else if metal.is_some() {
                group(rate)
            } else {
                num(rate, 2, false)
            };
            any_metal |= metal.is_some();
            let mut delta = None;
            let cur_rate = jv_f(&c["rate"]);
            if let Some(p) = hist.iter().filter_map(|h| find(h, &cc)).find(|x| jv_f(&x["rate"]) != cur_rate) {
                let dl = rate - jv_f(&p["rate"]).unwrap_or(0.0) * k;
                if dl.abs() >= if metal.is_some() { 0.05 } else { 0.005 } {
                    let s = if metal.is_some() { let v = num(dl.abs(), 1, true); if dl.abs() >= 1000.0 { group(dl.abs()) } else { v } } else { num(dl.abs(), 2, false) };
                    delta = Some((format!("{}{}", if dl > 0.0 { "▲" } else { "▼" }, s), dl > 0.0));
                }
            }
            self.rows.push(Row { name: metal.map(|m| m.to_string()).unwrap_or(cc), rate: txt, delta });
        }
        self.title = format!("Курс НБУ{}{}", if date.is_empty() { String::new() } else { format!(" · {date}") }, if any_metal { " · мет. ₴/г" } else { "" });
    }
    fn vcenter(&self) -> bool {
        true
    }
    fn content(&mut self, cv: &mut Cv, w: f32, _env: &Env) -> f32 {
        let nm = T::new(11.0).semi().c("#9FB6CC");
        let rt = T::new(13.0).semi().right();
        let row_h = cv.line_h(&rt).max(cv.line_h(&nm)) + 2.0;
        let total = (row_h * self.rows.len() as f32).max(0.0);
        if cv.dry {
            return total;
        }
        for (i, r) in self.rows.iter().enumerate() {
            let y = i as f32 * row_h + 1.0;
            cv.text(&nm, &r.name, 0.0, y + (row_h - 2.0 - cv.line_h(&nm)) / 2.0, 34.0);
            cv.text(&rt, &r.rate, 34.0, y, w - 34.0 - 44.0 - 5.0);
            if let Some((d, up)) = &r.delta {
                let dt = T::new(9.0).c(if *up { "#FF8A7A" } else { "#7FD39A" });
                cv.text(&dt, d, w - 44.0, y + (row_h - 2.0 - cv.line_h(&dt)) / 2.0, 44.0);
            }
        }
        total
    }
}
