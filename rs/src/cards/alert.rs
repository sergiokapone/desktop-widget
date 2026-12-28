// Повітряна тривога: alerts.in.ua (з alertToken: червоний/жовтий рівні) або ubilling.net.ua без ключа.
use crate::card::*;
use crate::gfx::*;
use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use serde_json::Value;

/// Області й міста, які знає запасне джерело без ключа (і так само називає alerts.in.ua)
pub const REGIONS: [&str; 26] = [
    "м. Київ", "Вінницька область", "Волинська область", "Дніпропетровська область", "Донецька область", "Житомирська область",
    "Закарпатська область", "Запорізька область", "Івано-Франківська область", "Київська область", "Кіровоградська область",
    "Луганська область", "Львівська область", "Миколаївська область", "Одеська область", "Полтавська область", "Рівненська область",
    "Сумська область", "Тернопільська область", "Харківська область", "Херсонська область", "Хмельницька область", "Черкаська область",
    "Чернівецька область", "Чернігівська область", "Севастополь",
];

/// Область міста чи району, вписаного в alertRegion (пише вікно налаштувань); для іншого значення alertRegion не діє
fn oblast_of(env: &Env, region: &str) -> Option<String> {
    let o = env.cfg.get("alertOblast")?;
    (o.get("region")?.as_str()? == region).then(|| o.get("oblast")?.as_str().map(str::to_string)).flatten()
}

/// Тривоги alerts.in.ua, що стосуються місця: саме воно, а також оголошені на всю його область
fn own_alerts<'a>(all: &[&'a Value], names: &[String], oblast: Option<&str>) -> Vec<&'a Value> {
    all.iter().copied().filter(|a| names.contains(&s(a, "location_title")) || oblast.map_or(false, |o| s(a, "location_title") == o)).collect()
}

pub struct Alert {
    lvl: u8, // 0 немає, 1 жовта, 2 червона
    state: String,
    since: String,
    next: Option<DateTime<Local>>,
    prev_lvl: Option<u8>,
    region: String,
    ok_at: Option<DateTime<Local>>, // коли востаннє прийшли справжні дані
    born: DateTime<Local>,
    stale: bool, // даних немає довше за кілька опитувань: «тривоги немає» вже не можна стверджувати
}

impl Alert {
    pub fn new(env: &Env) -> Alert {
        Alert { lvl: 0, state: "Тривога…".into(), since: String::new(), next: None, prev_lvl: None, region: env.cfg.s("alertRegion", "м. Київ").trim().to_string(), ok_at: None, born: env.now, stale: false }
    }
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").trim().to_string()
}

impl Card for Alert {
    fn key(&self) -> String {
        "alert".into()
    }
    fn title(&self) -> Option<String> {
        Some(format!("Тривога · {}", self.region))
    }
    fn chrome(&self) -> Chrome {
        let bg = match self.lvl {
            2 => Some(hex("#C0551515")),
            1 => Some(hex("#C04A3808")),
            _ => None,
        };
        Chrome { bg, ..Default::default() }
    }
    fn warn(&self) -> u8 {
        self.lvl
    }
    fn refresh(&mut self) {
        self.next = None;
    }
    fn tick(&mut self, env: &mut Env) {
        let limit = (env.cfg.i("alertSeconds", 60).max(15) * 3).max(180);
        self.stale = (env.now - self.ok_at.unwrap_or(self.born)).num_seconds() > limit;
        if self.next.map_or(true, |n| env.now >= n) {
            self.next = Some(env.now + chrono::Duration::seconds(env.cfg.i("alertSeconds", 60).max(15)));
            let tok = env.cfg.s("alertToken", "");
            if !tok.is_empty() {
                env.fetch("alert|", "https://api.alerts.in.ua/v1/alerts/active.json", vec![("Authorization".into(), format!("Bearer {tok}"))]);
            } else {
                env.fetch("alert|", "https://ubilling.net.ua/aerialalerts/", vec![]);
            }
        }
    }
    fn data(&mut self, _sub: &str, res: Result<String, String>, env: &mut Env) {
        let t = match res {
            Ok(t) => t,
            Err(e) => {
                env.log(&format!("alert fetch: {e}"));
                self.next = Some(env.now + chrono::Duration::seconds(60));
                return;
            }
        };
        let Ok(j) = serde_json::from_str::<Value>(&t) else { return };
        // відповідь без самого списку (помилка сервера) - це не «тривоги немає»
        if !j.get(if env.cfg.s("alertToken", "").is_empty() { "states" } else { "alerts" }).map_or(false, |x| x.is_object() || x.is_array()) {
            env.log("alert: у відповіді немає списку тривог");
            return;
        }
        self.ok_at = Some(env.now);
        self.stale = false;
        let reg = self.region.clone();
        let (mut lvl, mut label, mut sub) = (0u8, String::new(), String::new());
        let type_names = [("air_raid", "Повітряна тривога"), ("artillery_shelling", "Загроза артобстрілу"), ("urban_fights", "Вуличні бої"), ("chemical", "Хімічна загроза"), ("nuclear", "Радіаційна загроза")];
        if !env.cfg.s("alertToken", "").is_empty() {
            let all: Vec<&Value> = j.get("alerts").and_then(|a| a.as_array()).map(|a| a.iter().collect()).unwrap_or_default();
            let mut alts = vec![reg.clone()];
            if reg == "Київ" {
                alts.push("м. Київ".into());
            } else if reg == "м. Київ" {
                alts.push("Київ".into());
            }
            let exact = own_alerts(&all, &alts, oblast_of(env, &reg).as_deref());
            let sub_hits: Vec<&Value> = if exact.is_empty() { all.iter().copied().filter(|a| alts.contains(&s(a, "location_oblast"))).collect() } else { vec![] };
            let hits: &Vec<&Value> = if !exact.is_empty() { &exact } else { &sub_hits };
            if !hits.is_empty() {
                let is_red = |a: &&Value| s(a, "alert_level").to_lowercase() != "yellow";
                let has_red = hits.iter().any(is_red);
                lvl = if !exact.is_empty() && has_red { 2 } else { 1 };
                let pick = if has_red { hits.iter().find(|a| is_red(a)).unwrap() } else { hits[0] };
                let ch = DateTime::parse_from_rfc3339(&s(pick, "started_at")).ok().map(|d| d.with_timezone(&Local));
                let at = s(pick, "alert_type");
                let tn = type_names.iter().find(|(k, _)| *k == at).map(|x| x.1).unwrap_or("Повітряна тривога").to_string();
                if !exact.is_empty() {
                    label = if lvl == 2 { tn.to_uppercase() } else { "ЖОВТА ТРИВОГА".into() };
                } else {
                    label = "ЧАСТКОВА ТРИВОГА".into();
                }
                if let Some(ch) = ch {
                    let sp = fmt_span((env.now - ch).num_minutes() as f64).unwrap_or_default();
                    sub = format!("з {}", ch.format("%H:%M")) + &if sp.is_empty() { String::new() } else { format!(" · {sp}") };
                }
                if exact.is_empty() {
                    sub = format!("{}{} р-н/гром.", if sub.is_empty() { String::new() } else { format!("{sub} · ") }, sub_hits.len());
                } else if lvl == 1 && at != "air_raid" {
                    sub = format!("{tn} · {sub}");
                }
            }
        } else {
            // без ключа є лише області: для міста беремо його область
            let st = j.get("states").and_then(|x| x.get(&reg).or_else(|| x.get(oblast_of(env, &reg)?)));
            match st {
                None => {
                    self.state = "Немає області".into();
                    self.since = format!("У даних немає: {reg}");
                    self.lvl = 0;
                    return;
                }
                Some(st) => {
                    if st.get("alertnow").and_then(|x| x.as_bool()).unwrap_or(false) {
                        lvl = 2;
                        label = "ПОВІТРЯНА ТРИВОГА".into();
                        if let Ok(n) = NaiveDateTime::parse_from_str(&s(st, "changed"), "%Y-%m-%d %H:%M:%S") {
                            if let Some(ch) = Local.from_local_datetime(&n).single() {
                                let sp = fmt_span((env.now - ch).num_minutes() as f64).unwrap_or_default();
                                sub = format!("з {}", ch.format("%H:%M")) + &if sp.is_empty() { String::new() } else { format!(" · {sp}") };
                            }
                        }
                    }
                }
            }
        }
        self.lvl = lvl;
        match lvl {
            0 => {
                self.state = "Тривоги немає".into();
                self.since = format!("оновлено {}", env.now.format("%H:%M"));
            }
            _ => {
                self.state = label;
                self.since = sub;
            }
        }
        if let Some(p) = self.prev_lvl {
            if p != lvl {
                let bt = match (lvl, p) {
                    (2, 1) => "Тривога: ЧЕРВОНИЙ рівень",
                    (2, _) => "Повітряна тривога",
                    (1, 2) => "Тривога: жовтий рівень",
                    (1, _) => "Жовта тривога",
                    _ => "Відбій тривоги",
                };
                env.toast.push((bt.into(), reg));
            }
        }
        self.prev_lvl = Some(lvl);
    }
    fn vcenter(&self) -> bool {
        true
    }
    fn content(&mut self, cv: &mut Cv, w: f32, _env: &Env) -> f32 {
        let (size, col) = match self.lvl {
            0 if self.stale => (14.0, "#8A97A6"),
            2 => (12.0, "#FF6A5C"),
            1 => (12.0, "#FFD34D"),
            _ if self.state == "Тривога…" || self.state == "Немає області" => (14.0, "#8A97A6"),
            _ => (14.0, "#47C97A"),
        };
        let t1 = T::new(size).semi().c(col).wrap();
        let t2 = T::new(9.5).op(0.8).wrap();
        let (state, since) = if self.stale {
            let at = self.ok_at.map_or("даних ще не було".to_string(), |t| format!("дані на {}", t.format("%H:%M")));
            // остання відома тривога лишається на екрані, але з поміткою, що зв'язку немає
            if self.lvl == 0 { ("Немає зв'язку".to_string(), at) } else { (self.state.clone(), format!("немає зв'язку, {at}")) }
        } else {
            (self.state.clone(), self.since.clone())
        };
        let h1 = cv.text(&t1, &state, 0.0, 0.0, w);
        let h2 = cv.text(&t2, &since, 0.0, h1, w);
        h1 + h2
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn city_gets_oblast_wide_alerts() {
        let list = [json!({"location_title": "Львівська область"}), json!({"location_title": "Стрийський район", "location_oblast": "Львівська область"})];
        let all: Vec<&Value> = list.iter().collect();
        let names = vec!["м. Львів".to_string()];
        assert!(own_alerts(&all, &names, None).is_empty());
        assert_eq!(own_alerts(&all, &names, Some("Львівська область")).len(), 1);
    }
}
