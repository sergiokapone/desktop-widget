// Курс НБУ (bank.gov.ua): валюти й дорогоцінні метали (за грам), зміна відносно попереднього дня
use crate::card::*;
use crate::gfx::*;
use chrono::{DateTime, Local, NaiveDate};
use serde_json::Value;

struct Row {
    name: String,
    rate: String,
    delta: Option<(String, bool)>, // текст, зросло?
    tom: Option<(String, u8)>,     // курс на наступний робочий день (вже оголошений НБУ): текст, 0 те саме / 1 зросте / 2 впаде
}

pub struct Rates {
    next: Option<DateTime<Local>>,
    rows: Vec<Row>,
    title: String,
    tom_date: String,
    series: Vec<(String, Vec<f64>)>, // 30 днів для підказки
}

impl Rates {
    pub fn new() -> Rates {
        Rates { next: None, rows: vec![], title: "Курс НБУ".into(), tom_date: String::new(), series: vec![] }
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
    fn tip_series(&self) -> Vec<(String, Vec<f64>)> {
        self.series.clone()
    }
    fn tick(&mut self, env: &mut Env) {
        if self.next.map_or(true, |n| env.now >= n) {
            self.next = Some(env.now + chrono::Duration::minutes(env.cfg.i("ratesMinutes", 60).max(10)));
            // ряд за 30 днів для міні-графіка в підказці: окремий запит на кожну валюту (valcode + start/end)
            let ccs = env.cfg.strs("rates");
            env.spawn("rates|series", move || {
                let end = chrono::Local::now().date_naive();
                let start = end - chrono::Duration::days(30);
                let mut out = serde_json::Map::new();
                for cc in ccs {
                    let url = format!("https://bank.gov.ua/NBU_Exchange/exchange_site?start={}&end={}&valcode={}&sort=exchangedate&order=asc&json",  start.format("%Y%m%d"), end.format("%Y%m%d"), cc.to_lowercase());
                    let Some(v) = crate::card::agent().get(&url).call().ok().and_then(|r| r.into_string().ok()).and_then(|s| serde_json::from_str::<Value>(&s).ok()) else { continue };
                    let vals: Vec<f64> = v.as_array().map(|a| a.iter().filter_map(|x| jv_f(&x["rate"])).collect()).unwrap_or_default();
                    out.insert(cc, serde_json::json!(vals));
                }
                Ok(Value::Object(out).to_string())
            });
            env.spawn("rates|", || {
                let a = crate::card::agent().get("https://bank.gov.ua/NBUStatService/v1/statdirectory/exchange?json").call().map_err(|e| e.to_string())?.into_string().map_err(|e| e.to_string())?;
                let mut cur: Value = serde_json::from_str(&a).map_err(|e| e.to_string())?;
                let mut next_v = Value::Null;
                // НБУ публікує курс на наступний робочий день наперед (у неділю вже є курс на понеділок);
                // показуємо курс, чинний СЬОГОДНІ, а не завтрашній
                let today = chrono::Local::now().date_naive();
                let pub_date = cur[0]["exchangedate"].as_str().and_then(|s| NaiveDate::parse_from_str(s, "%d.%m.%Y").ok());
                if pub_date.map_or(false, |d| d > today) {
                    let url = format!("https://bank.gov.ua/NBUStatService/v1/statdirectory/exchange?json&date={}", today.format("%Y%m%d"));
                    let announced = cur.clone();
                    if let Some(v) = crate::card::agent().get(&url).call().ok().and_then(|r| r.into_string().ok()).and_then(|s| serde_json::from_str::<Value>(&s).ok()).filter(|v| v.as_array().map_or(false, |a| !a.is_empty())) {
                        cur = v;
                        next_v = announced;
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
                Ok(serde_json::json!({ "cur": cur, "next": next_v, "hist": hist }).to_string())
            });
        }
    }
    fn data(&mut self, sub: &str, res: Result<String, String>, env: &mut Env) {
        if sub == "series" {
            let Some(o) = res.ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return };
            self.series = env
                .cfg
                .strs("rates")
                .into_iter()
                .filter_map(|cc| {
                    let (name, k) = match cc.as_str() {
                        "XAU" => ("Au".to_string(), 1.0 / 31.1035),
                        "XAG" => ("Ag".to_string(), 1.0 / 31.1035),
                        "XPT" => ("Pt".to_string(), 1.0 / 31.1035),
                        "XPD" => ("Pd".to_string(), 1.0 / 31.1035),
                        _ => (cc.clone(), 1.0),
                    };
                    let v: Vec<f64> = o[&cc].as_array()?.iter().filter_map(|x| x.as_f64()).map(|x| x * k).collect();
                    (v.len() >= 2).then_some((name, v))
                })
                .collect();
            return;
        }
        let Ok(t) = res else {
            self.next = Some(env.now + chrono::Duration::seconds(60));
            return;
        };
        let Ok(o) = serde_json::from_str::<Value>(&t) else { return };
        let cur = o["cur"].as_array().cloned().unwrap_or_default();
        let hist: Vec<Vec<Value>> = o["hist"].as_array().map(|h| h.iter().map(|x| x.as_array().cloned().unwrap_or_default()).collect()).unwrap_or_default();
        let tomorrow = o["next"].as_array().cloned().unwrap_or_default();
        self.tom_date = tomorrow.first().and_then(|x| x["exchangedate"].as_str()).map(|d| d.chars().take(5).collect()).unwrap_or_default();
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
            let is_m = metal.is_some();
            let fmt_rate = |r: f64| if is_m && r < 100.0 { num(r, 1, false) } else if is_m { group(r) } else { num(r, 2, false) };
            let fmt_delta = |dl: f64| if is_m { let v = num(dl.abs(), 1, true); if dl.abs() >= 1000.0 { group(dl.abs()) } else { v } } else { num(dl.abs(), 2, false) };
            let min_d = if is_m { 0.05 } else { 0.005 };
            let txt = fmt_rate(rate);
            any_metal |= metal.is_some();
            let mut delta = None;
            let cur_rate = jv_f(&c["rate"]);
            if let Some(p) = hist.iter().filter_map(|h| find(h, &cc)).find(|x| jv_f(&x["rate"]) != cur_rate) {
                let dl = rate - jv_f(&p["rate"]).unwrap_or(0.0) * k;
                if dl.abs() >= min_d {
                    delta = Some((format!("{}{}", if dl > 0.0 { "▲" } else { "▼" }, fmt_delta(dl)), dl > 0.0));
                }
            }
            let tom = find(&tomorrow, &cc).and_then(|x| jv_f(&x["rate"])).map(|tr| {
                let tr = tr * k;
                let dl = tr - rate;
                (fmt_rate(tr), if dl.abs() < min_d { 0 } else if dl > 0.0 { 1 } else { 2 })
            });
            self.rows.push(Row { name: metal.map(|m| m.to_string()).unwrap_or(cc), rate: txt, delta, tom });
        }
        self.title = format!("Курс НБУ{}{}", if date.is_empty() { String::new() } else { format!(" · {date}") }, if any_metal { " · мет. ₴/г" } else { "" });
        if !self.tom_date.is_empty() && !date.is_empty() && self.rows.iter().any(|r| r.tom.is_some()) {
            self.title = format!("НБУ · {date}→{}{}", self.tom_date, if any_metal { " · мет. ₴/г" } else { "" });
        }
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
        // є курс на завтра: «сьогодні ▲ завтра» (напрямок кольором і трикутником між значеннями), зміну до вчора тоді не показуємо - картка вузька
        let tcol = self.rows.iter().filter_map(|r| r.tom.as_ref()).map(|(t, _)| cv.width(&rt, t)).fold(0.0f32, f32::max);
        let aw = 13.0;
        for (i, r) in self.rows.iter().enumerate() {
            let y = i as f32 * row_h + 1.0;
            cv.text(&nm, &r.name, 0.0, y + (row_h - 2.0 - cv.line_h(&nm)) / 2.0, 34.0);
            if let (Some((t, dir)), true) = (&r.tom, tcol > 0.0) {
                let c = match dir { 1 => "#FF8A7A", 2 => "#7FD39A", _ => "#9FB6CC" };
                let edge = w - 2.0;
                let today_right = edge - tcol - aw;
                cv.text(&rt, &r.rate, 34.0, y, (today_right - 34.0).max(10.0));
                let g = T::new(9.0).c(c);
                cv.text(&g, match dir { 1 => "▲", 2 => "▼", _ => "=" }, today_right + 2.0, y + (row_h - 2.0 - cv.line_h(&g)) / 2.0, aw);
                cv.text(&rt.clone().c(if *dir == 0 { "#D5DEE7" } else { c }), t, today_right + aw, y, tcol + 1.0);
            } else {
                cv.text(&rt, &r.rate, 34.0, y, w - 34.0 - 44.0 - 5.0);
                if let Some((d, up)) = &r.delta {
                    let dt = T::new(9.0).c(if *up { "#FF8A7A" } else { "#7FD39A" });
                    cv.text(&dt, d, w - 44.0, y + (row_h - 2.0 - cv.line_h(&dt)) / 2.0, 44.0);
                }
            }
        }
        total
    }
}
