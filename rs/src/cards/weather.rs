// Погода (Open-Meteo): поточна, діапазон, подробиці, схід/захід, прогноз на 3 дні. Кеш: last-weather.json
use crate::card::*;
use crate::gfx::*;
use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, Timelike};
use serde_json::Value;

pub struct Weather {
    next: Option<DateTime<Local>>,
    j: Option<Value>,
}

pub fn wx_info(code: i64, is_day: bool) -> (&'static str, &'static str, &'static str) {
    match code {
        0 => {
            if is_day {
                ("\u{2600}", "#FFC845", "ясно")
            } else {
                ("\u{263E}", "#CFE0F5", "ясно")
            }
        }
        1 => ("\u{2600}", "#FFC845", "переважно ясно"),
        2 => ("\u{26C5}", "#C9D6E3", "мінлива хмарність"),
        3 => ("\u{2601}", "#AFC0D0", "хмарно"),
        45 | 48 => ("\u{2261}", "#B8C4CF", "туман"),
        51 | 53 | 55 | 56 | 57 => ("\u{2602}", "#7EC3FF", "мряка"),
        61 | 63 | 65 | 66 | 67 => ("\u{2614}", "#5AAEFF", "дощ"),
        71 | 73 | 75 | 77 => ("\u{2744}", "#E8F4FF", "сніг"),
        80..=82 => ("\u{2614}", "#3E9BFF", "злива"),
        85 | 86 => ("\u{2744}", "#E8F4FF", "снігопад"),
        c if c >= 95 => ("\u{26A1}", "#FFD23F", "гроза"),
        _ => ("?", "#FFFFFF", ""),
    }
}

fn compass(deg: f64) -> &'static str {
    ["Пн", "ПнСх", "Сх", "ПдСх", "Пд", "ПдЗх", "Зх", "ПнЗх"][((deg / 45.0).round() as usize) % 8]
}

struct Hour {
    at: NaiveDateTime,
    temp: f64,
    prob: f64,
    code: i64,
    day: bool,
}

/// Погодинний прогноз від поточної години на добу вперед (25 точок); години - за часом місця прогнозу
fn hours(j: &Value, utc: NaiveDateTime) -> Vec<Hour> {
    let now = utc + chrono::Duration::seconds(j["utc_offset_seconds"].as_i64().unwrap_or(0));
    let h = &j["hourly"];
    let Some(tm) = h["time"].as_array() else { return vec![] };
    tm.iter()
        .enumerate()
        .filter_map(|(i, t)| {
            let at = NaiveDateTime::parse_from_str(t.as_str()?, "%Y-%m-%dT%H:%M").ok()?;
            if at + chrono::Duration::hours(1) <= now {
                return None;
            }
            Some(Hour { at, temp: jv_f(&h["temperature_2m"][i])?, prob: jv_f(&h["precipitation_probability"][i]).unwrap_or(0.0), code: h["weather_code"][i].as_i64().unwrap_or(-1), day: h["is_day"][i].as_i64().unwrap_or(1) != 0 })
        })
        .take(25)
        .collect()
}

/// Шкала кривої температури: не вужча за 8°, інакше коливання в пів градуса розтягувалось на всю висоту, а підписи (цілі градуси) були однакові
fn temp_scale(hs: &[Hour]) -> (f64, f64) {
    let (lo, hi) = hs.iter().fold((f64::MAX, f64::MIN), |a, h| (a.0.min(h.temp), a.1.max(h.temp)));
    let add = ((8.0 - (hi - lo)) / 2.0).max(0.0);
    (lo - add, hi + add)
}

impl Weather {
    pub fn new(env: &Env) -> Weather {
        // кеш власний, а якщо його ще нема - беремо кеш старого віджета, щоб картка не була порожньою до першого завантаження
        let t = std::fs::read_to_string(env.cache.join("last-weather.json")).or_else(|_| std::fs::read_to_string(env.root.join("last-weather.json"))).ok();
        let j = t.and_then(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok());
        Weather { next: None, j }
    }
    fn publish_sun(&self, env: &mut Env) {
        let Some(j) = &self.j else { return };
        let p = |k: &str| -> Vec<NaiveDateTime> { j["daily"][k].as_array().map(|a| a.iter().filter_map(|x| x.as_str().and_then(|s| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M").ok())).collect()).unwrap_or_default() };
        let (sr, ss) = (p("sunrise"), p("sunset"));
        if !sr.is_empty() {
            env.wx_sun = Some(WxSun { sunrise: sr, sunset: ss });
        }
    }
}

impl Card for Weather {
    fn key(&self) -> String {
        "weather".into()
    }
    fn refresh(&mut self) {
        self.next = None;
    }
    fn tick(&mut self, env: &mut Env) {
        if self.next.is_none() {
            self.publish_sun(env);
        }
        if self.next.map_or(true, |n| env.now >= n) {
            self.next = Some(env.now + chrono::Duration::seconds((env.cfg.f("weatherMinutes", 5.0).max(1.0) * 60.0) as i64));
            let (la, lo) = (env.cfg.f("lat", 50.4501), env.cfg.f("lon", 30.5234));
            env.fetch("weather|", &format!("https://api.open-meteo.com/v1/forecast?latitude={la}&longitude={lo}&current=temperature_2m,apparent_temperature,relative_humidity_2m,pressure_msl,weather_code,wind_speed_10m,wind_direction_10m,is_day&daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max,sunrise,sunset&hourly=temperature_2m,precipitation_probability,weather_code,is_day&timezone=auto&forecast_days=6"), vec![]);
        }
    }
    fn data(&mut self, _sub: &str, res: Result<String, String>, env: &mut Env) {
        match res {
            Ok(t) => {
                if let Ok(j) = serde_json::from_str::<Value>(&t) {
                    let _ = std::fs::write(env.cache.join("last-weather.json"), &t);
                    self.j = Some(j);
                    self.publish_sun(env);
                    env.log("weather ok");
                }
            }
            Err(e) => {
                env.log(&format!("weather fail: {e}"));
                self.next = Some(env.now + chrono::Duration::minutes(2));
            }
        }
    }
    fn wide(&self, env: &Env) -> bool {
        env.horiz
    }
    /// Найближчі 24 години: значки, підписана крива температури й підписані стовпчики ймовірності опадів
    fn details(&self, cv: &mut Cv, w: f32, env: &Env) -> f32 {
        let Some(hs) = self.j.as_ref().map(|j| hours(j, env.now.with_timezone(&chrono::Utc).naive_utc())).filter(|h| h.len() >= 6) else { return 0.0 };
        let pmax = hs.iter().map(|h| h.prob).fold(0.0, f64::max);
        let (y_cap, y_ico, y_cur, h_cur) = (16.0f32, 29.0f32, 64.0f32, 38.0f32);
        let y_pr = y_cur + h_cur + 7.0;
        let h_pr = if pmax > 0.0 { 40.0 } else { 0.0 };
        let y_ax = y_pr + h_pr;
        let total = y_ax + 12.0;
        if cv.dry {
            return total;
        }
        cv.text(&T::new(11.0).semi().c("#F2F5F8"), &format!("Найближчі {} год", hs.len() - 1), 0.0, 0.0, w);
        let cap = T::new(9.0);
        cv.text(&cap.clone().c("#FFB547"), "Температура, °C", 0.0, y_cap, w);
        let rain = cap.c("#7EC3FF");
        if pmax > 0.0 {
            cv.text(&rain, &format!("Імовірність опадів, до {}%", num(pmax, 0, true)), 0.0, y_pr, w);
        } else {
            cv.text(&rain.right(), "без опадів", 0.0, y_cap, w);
        }
        let m = 9.0; // поля, щоб крайні підписи не обрізались
        let step = (w - 2.0 * m) / (hs.len() - 1) as f32;
        let px = |i: usize| m + i as f32 * step;
        let (lo, hi) = temp_scale(&hs);
        let py = |t: f64| y_cur + h_cur * (1.0 - ((t - lo) / (hi - lo)) as f32);
        let ic = T::new(12.0).sym().center();
        let tt = T::new(9.0).semi().c("#F2F5F8").center();
        let ax = T::new(8.5).c("#9FB6CC").center();
        // північ: межа доби
        for (i, h) in hs.iter().enumerate().filter(|(i, h)| *i > 0 && h.at.hour() == 0) {
            let _ = h;
            cv.rect(px(i), y_cur - 14.0, 1.0, y_ax - y_cur + 14.0, 0.0, hex("#30FFFFFF"));
        }
        if lo < 0.0 && hi > 0.0 {
            cv.rect(m, py(0.0), w - 2.0 * m, 1.0, 0.0, hex("#337EC3FF")); // нуль градусів
        }
        let pts: Vec<(f32, f32)> = hs.iter().enumerate().map(|(i, h)| (px(i), py(h.temp))).collect();
        let mut area = pts.clone();
        area.push((px(hs.len() - 1), y_cur + h_cur));
        area.push((px(0), y_cur + h_cur));
        cv.poly_fill(&area, hex("#22FFB547"));
        cv.polyline(&pts, hex("#FFB547"), 1.6);
        if h_pr > 0.0 {
            for (i, h) in hs.iter().enumerate() {
                let bh = (h.prob / 100.0) as f32 * (h_pr - 14.0);
                if bh > 0.0 {
                    cv.rect(px(i) - step * 0.36, y_ax - bh, step * 0.72, bh, 1.0, hex("#5AAEFF"));
                }
            }
            cv.rect(m, y_ax, w - 2.0 * m, 1.0, 0.0, hex("#22FFFFFF"));
        }
        for (i, h) in hs.iter().enumerate().filter(|(_, h)| h.at.hour() % 3 == 0) {
            let x = px(i);
            let (g, c, _) = wx_info(h.code, h.day);
            cv.text(&ic.clone().c(c), g, x - 12.0, y_ico, 24.0);
            cv.text(&tt, &format!("{}°", h.temp.round() as i64), x - 12.0, py(h.temp) - 14.0, 24.0);
            cv.circle(x, py(h.temp), 1.8, hex("#FFB547"));
            cv.text(&ax, &if h.at.hour() == 0 { DAYS_SHORT[h.at.weekday().num_days_from_sunday() as usize].to_string() } else { h.at.hour().to_string() }, x - 12.0, y_ax + 1.0, 24.0);
        }
        total
    }
    fn content(&mut self, cv: &mut Cv, w_all: f32, env: &Env) -> f32 {
        let hz = env.horiz;
        // горизонтально: поточна погода зліва, прогноз справа (5 днів), розділювач 1 px, відступи 10
        let w = if hz { (w_all - 21.0) / 2.0 } else { w_all };
        let Some(j) = &self.j else {
            return cv.text(&T::new(10.5).op(0.7), "Погода…", 0.0, 0.0, w);
        };
        let cur = &j["current"];
        let dly = &j["daily"];
        let code = cur["weather_code"].as_i64().unwrap_or(-1);
        let (glyph, gcol, desc) = wx_info(code, cur["is_day"].as_i64().unwrap_or(1) != 0);
        let temp = jv_f(&cur["temperature_2m"]).unwrap_or(0.0).round() as i64;
        let dmax = jv_f(&dly["temperature_2m_max"][0]).unwrap_or(0.0).round() as i64;
        let dmin = jv_f(&dly["temperature_2m_min"][0]).unwrap_or(0.0).round() as i64;
        let city = env.cfg.s("city", "");
        let pp0 = jv_f(&dly["precipitation_probability_max"][0]).map(|x| x as i64);
        let p_hpa = jv_f(&cur["pressure_msl"]).or_else(|| jv_f(&cur["surface_pressure"]));
        let p_mm = p_hpa.map(|p| (p * 0.750062).round() as i64);
        let mut det = vec![
            format!("Відчувається {}°", jv_f(&cur["apparent_temperature"]).unwrap_or(0.0).round() as i64),
            format!("Вологість {}%{}", jv_f(&cur["relative_humidity_2m"]).unwrap_or(0.0) as i64, pp0.map(|p| format!(" · Опади {p}%")).unwrap_or_default()),
            format!("Вітер {} км/год {}", jv_f(&cur["wind_speed_10m"]).unwrap_or(0.0).round() as i64, compass(jv_f(&cur["wind_direction_10m"]).unwrap_or(0.0))),
        ];
        if let Some(p) = p_mm {
            det.push(format!("Тиск {p} мм"));
        }
        let details = det.join("\n");

        let t_icon = T::new(34.0).sym().c(gcol);
        let t_desc = T::new(10.5).wrap();
        let t_temp = T::new(24.0).light().right();
        let t_range = T::new(10.5).op(0.8).right();
        let t_city = T::new(11.0).semi().right();
        let t_det = T::new(10.0).op(0.8).wrap();
        let t_sun = T::new(10.0);

        let desc_txt = cap(desc);
        let left_h = cv.line_h(&t_icon) + (cv.measure(&t_desc, &desc_txt, 76.0).1 - 2.0);
        let right_h = cv.line_h(&t_temp) + cv.line_h(&t_range) + cv.line_h(&t_city);
        let top_h = left_h.max(right_h);
        let det_h = cv.measure(&t_det, &details, w).1;
        let sun_h = cv.line_h(&t_sun);
        let y_det = top_h + 2.0;
        let y_sun = y_det + det_h + 3.0;
        let main_h = y_sun + sun_h;

        // прогноз (3 дні)
        let days = dly["time"].as_array().map(|a| a.len()).unwrap_or(1);
        let max_d = (if hz { 5 } else { 3 }).min(days.saturating_sub(1));
        let t_day = T::new(10.5);
        let t_fi = T::new(14.0).sym().center();
        let t_fr = T::new(10.0).right();
        let row_h = cv.line_h(&t_day).max(cv.line_h(&t_fi)).max(cv.line_h(&t_fr));
        let fc_h = if max_d > 0 { 4.0 + 1.0 + 3.0 + row_h * max_d as f32 } else { 0.0 };
        let total = if hz { main_h.max(row_h * max_d as f32) } else { main_h + fc_h };
        if cv.dry {
            return total;
        }
        // верхній ряд
        let ix = 2.0;
        let ly = (top_h - left_h) / 2.0;
        cv.text(&t_icon, glyph, ix, ly, 60.0);
        cv.text(&t_desc, &desc_txt, 0.0, ly + cv.line_h(&t_icon) - 2.0, 76.0);
        let ry = (top_h - right_h) / 2.0;
        cv.text(&t_temp, &format!("{temp}°C"), 0.0, ry, w);
        cv.text(&t_range, &format!("{dmax}° / {dmin}°"), 0.0, ry + cv.line_h(&t_temp), w);
        cv.text(&t_city, &city, 0.0, ry + cv.line_h(&t_temp) + cv.line_h(&t_range), w);
        cv.text(&t_det, &details, 0.0, y_det, w);
        if let (Some(sr), Some(ss)) = (dly["sunrise"][0].as_str(), dly["sunset"][0].as_str()) {
            cv.text(&t_sun.clone().c("#FFC845"), &format!("Схід {}", sr.get(11..16).unwrap_or("")), 0.0, y_sun, w / 2.0);
            cv.text(&t_sun.clone().c("#FF9A6A").right(), &format!("Захід {}", ss.get(11..16).unwrap_or("")), w / 2.0, y_sun, w / 2.0);
        }
        // прогноз
        if max_d > 0 {
            let (fx, mut y) = if hz { (w + 10.0 + 1.0 + 10.0, 0.0) } else { (0.0, main_h + 4.0) };
            if hz {
                cv.rect(w + 10.0, 2.0, 1.0, total - 4.0, 0.0, hex("#30FFFFFF"));
            } else {
                cv.rect(0.0, y, w, 1.0, 0.0, hex("#30FFFFFF"));
                y += 1.0 + 3.0;
            }
            for i in 1..=max_d {
                let d = dly["time"][i].as_str().and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
                let (g, c, _) = wx_info(dly["weather_code"][i].as_i64().unwrap_or(-1), true);
                let name = d.map(|d| DAYS[chrono::Datelike::weekday(&d).num_days_from_sunday() as usize]).unwrap_or("");
                cv.text(&t_day, name, fx, y + (row_h - cv.line_h(&t_day)) / 2.0, w - 78.0);
                cv.text(&t_fi.clone().c(c), g, fx + w - 78.0, y + (row_h - cv.line_h(&t_fi)) / 2.0, 22.0);
                let mx = jv_f(&dly["temperature_2m_max"][i]).unwrap_or(0.0).round() as i64;
                let mn = jv_f(&dly["temperature_2m_min"][i]).unwrap_or(0.0).round() as i64;
                cv.text(&t_fr, &format!("{mx}° / {mn}°"), fx + w - 56.0, y + (row_h - cv.line_h(&t_fr)) / 2.0, 56.0);
                y += row_h;
            }
        }
        total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_day_by_hours() {
        let time: Vec<String> = (0..48).map(|h| format!("2026-12-{}T{:02}:00", 26 + h / 24, h % 24)).collect();
        let j = serde_json::json!({ "utc_offset_seconds": 7200, "hourly": { "time": time, "temperature_2m": vec![1.5; 48], "precipitation_probability": vec![10; 48], "weather_code": vec![3; 48], "is_day": vec![1; 48] } });
        let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 26).unwrap().and_hms_opt(9, 40, 0).unwrap();
        let h = hours(&j, now);
        assert_eq!((h.len(), h[0].at.format("%H:%M").to_string()), (25, "11:00".to_string()));
        assert!(hours(&serde_json::json!({}), now).is_empty());
    }

    #[test]
    fn scale_of_small_changes() {
        let hs = |v: &[f64]| v.iter().map(|&temp| Hour { at: NaiveDateTime::default(), temp, prob: 0.0, code: 0, day: true }).collect::<Vec<_>>();
        assert_eq!(temp_scale(&hs(&[-1.0, 1.0])), (-4.0, 4.0)); // майже рівно: шкала 8°
        assert_eq!(temp_scale(&hs(&[-5.0, 7.0])), (-5.0, 7.0)); // великий розмах: на всю висоту
    }
}
