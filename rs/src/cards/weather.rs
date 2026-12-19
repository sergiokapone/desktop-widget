// Погода (Open-Meteo): поточна, діапазон, подробиці, схід/захід, прогноз на 3 дні. Кеш: last-weather.json
use crate::card::*;
use crate::gfx::*;
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime};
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
            env.fetch("weather|", &format!("https://api.open-meteo.com/v1/forecast?latitude={la}&longitude={lo}&current=temperature_2m,apparent_temperature,relative_humidity_2m,pressure_msl,weather_code,wind_speed_10m,wind_direction_10m,is_day&daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max,sunrise,sunset&timezone=auto&forecast_days=6"), vec![]);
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
