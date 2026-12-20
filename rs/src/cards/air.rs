// Повітря й УФ (Open-Meteo air-quality, без ключа)
use crate::card::*;
use crate::gfx::*;
use chrono::{DateTime, Local};
use serde_json::Value;

pub struct Air {
    next: Option<DateTime<Local>>,
    num: String,
    word: String,
    col: &'static str,
    pm: String,
    uv: String,
    uv_col: &'static str,
}

impl Air {
    pub fn new() -> Air {
        Air { next: None, num: "--".into(), word: String::new(), col: "#F2F5F8", pm: String::new(), uv: String::new(), uv_col: "#F2F5F8" }
    }
}

impl Card for Air {
    fn key(&self) -> String {
        "air".into()
    }
    fn title(&self) -> Option<String> {
        Some("Повітря й УФ".into())
    }
    fn refresh(&mut self) {
        self.next = None;
    }
    fn tick(&mut self, env: &mut Env) {
        if self.next.map_or(true, |n| env.now >= n) {
            self.next = Some(env.now + chrono::Duration::minutes(env.cfg.i("airMinutes", 30).max(10)));
            let (la, lo) = (env.cfg.f("lat", 50.4501), env.cfg.f("lon", 30.5234));
            env.fetch("air|", &format!("https://air-quality-api.open-meteo.com/v1/air-quality?latitude={la}&longitude={lo}&current=european_aqi,pm2_5,pm10,uv_index&timezone=auto"), vec![]);
        }
    }
    fn data(&mut self, _sub: &str, res: Result<String, String>, env: &mut Env) {
        let Ok(t) = res else {
            self.next = Some(env.now + chrono::Duration::seconds(60));
            return;
        };
        let Ok(j) = serde_json::from_str::<Value>(&t) else { return };
        let c = &j["current"];
        if let Some(aqi) = jv_f(&c["european_aqi"]) {
            let lv: [(f64, &str, &'static str); 6] = [(20.0, "добре", "#47C97A"), (40.0, "прийнятне", "#9BD35A"), (60.0, "помірне", "#FFD34D"), (80.0, "погане", "#FFA23D"), (100.0, "дуже погане", "#FF5A4D"), (9999.0, "небезпечне", "#C05AFF")];
            for l in lv {
                if aqi <= l.0 {
                    self.num = format!("{}", aqi.round() as i64);
                    self.word = l.1.into();
                    self.col = l.2;
                    break;
                }
            }
        }
        if let (Some(a), Some(b)) = (jv_f(&c["pm2_5"]), jv_f(&c["pm10"])) {
            self.pm = format!("PM2.5 {} · PM10 {} мкг/м³", num(a, 1, true), num(b, 1, true));
        }
        if let Some(uv) = jv_f(&c["uv_index"]) {
            let ul: [(f64, &str, &'static str); 5] = [(3.0, "низький", "#47C97A"), (6.0, "помірний", "#FFD34D"), (8.0, "високий", "#FFA23D"), (11.0, "дуже високий", "#FF5A4D"), (99.0, "екстремальний", "#C05AFF")];
            for l in ul {
                if uv < l.0 {
                    self.uv = format!("УФ {} · {}", num(uv, 1, true), l.1);
                    self.uv_col = l.2;
                    break;
                }
            }
        }
    }
    fn vcenter(&self) -> bool {
        true
    }
    fn content(&mut self, cv: &mut Cv, w: f32, _env: &Env) -> f32 {
        let tn = T::new(24.0).light().c(self.col);
        let cat = T::new(10.0).op(0.85);
        let word = T::new(12.0).semi().c(self.col);
        let pm = T::new(9.5).op(0.85);
        let uv = T::new(9.5).c(self.uv_col);
        let num_w = cv.width(&tn, &self.num) + 8.0;
        let num_h = cv.line_h(&tn) - 6.0; // Margin -4 зверху, -2 знизу
        let st_h = cv.line_h(&cat) + cv.line_h(&word);
        let top_h = num_h.max(st_h);
        let pm_h = if self.pm.is_empty() { cv.line_h(&pm) } else { cv.line_h(&pm) };
        let total = top_h + 2.0 + pm_h + 1.0 + cv.line_h(&uv);
        if cv.dry {
            return total;
        }
        cv.text(&tn, &self.num, 0.0, (top_h - num_h) / 2.0 - 4.0, num_w);
        let sy = (top_h - st_h) / 2.0;
        cv.text(&cat, "Якість повітря", num_w, sy, w - num_w);
        cv.text(&word, &self.word, num_w, sy + cv.line_h(&cat), w - num_w);
        cv.text(&pm, &self.pm, 0.0, top_h + 2.0, w);
        cv.text(&uv, &self.uv, 0.0, top_h + 2.0 + pm_h + 1.0, w);
        total
    }
}
