// Сонце й космічна погода: знімок NASA SDO (клік міняє діапазон), Kp-індекс, сонячний вітер, клас спалаху (NOAA SWPC)
use crate::card::*;
use crate::gfx::*;
use chrono::{DateTime, Local};
use serde_json::Value;
use tiny_skia as sk;

const BANDS: [(&str, &str); 3] = [("0193", "193 Å · корона"), ("0304", "304 Å · хромосфера"), ("HMIIC", "видимий диск")];

pub struct Space {
    next: Option<DateTime<Local>>,
    img: Option<sk::Pixmap>,
    idx: usize,
    kp: Option<(String, &'static str)>,
    wind: String,
    flare: Option<(String, &'static str)>,
}

impl Space {
    pub fn new() -> Space {
        Space { next: None, img: None, idx: 0, kp: None, wind: String::new(), flare: None }
    }
    fn fetch_img(&self, env: &Env) {
        let t = chrono::Utc::now().timestamp();
        env.fetch_bin("space|img", &format!("https://sdo.gsfc.nasa.gov/assets/img/latest/latest_256_{}.jpg?t={t}", BANDS[self.idx].0));
    }
}

impl Card for Space {
    fn key(&self) -> String {
        "space".into()
    }
    fn title(&self) -> Option<String> {
        Some("Сонце й космічна погода".into())
    }
    fn refresh(&mut self) {
        self.next = None;
    }
    fn tick(&mut self, env: &mut Env) {
        if self.next.map_or(true, |n| env.now >= n) {
            self.next = Some(env.now + chrono::Duration::minutes(15));
            env.spawn("space|txt", || {
                let get = |u: &str| crate::card::agent().get(u).call().ok().and_then(|r| r.into_string().ok()).and_then(|s| serde_json::from_str::<Value>(&s).ok());
                let mut o = serde_json::Map::new();
                if let Some(k) = get("https://services.swpc.noaa.gov/products/noaa-planetary-k-index.json") {
                    if let Some(v) = k.as_array().and_then(|a| a.last()).and_then(|x| x.get("Kp")) {
                        o.insert("kp".into(), v.clone());
                    }
                }
                if let Some(k) = get("https://services.swpc.noaa.gov/products/summary/solar-wind-speed.json") {
                    let v = if k.is_array() { k.as_array().and_then(|a| a.last()).cloned().unwrap_or(Value::Null) } else { k };
                    if let Some(s) = v.get("proton_speed") {
                        o.insert("wind".into(), s.clone());
                    }
                }
                if let Some(k) = get("https://services.swpc.noaa.gov/json/goes/primary/xray-flares-latest.json") {
                    if let Some(v) = k.as_array().and_then(|a| a.last()).and_then(|x| x.get("current_class")) {
                        o.insert("flare".into(), v.clone());
                    }
                }
                Ok(Value::Object(o).to_string())
            });
            self.fetch_img(env);
        }
    }
    fn data(&mut self, _sub: &str, res: Result<String, String>, _env: &mut Env) {
        let Ok(t) = res else { return };
        let Ok(o) = serde_json::from_str::<Value>(&t) else { return };
        if let Some(kp) = jv_f(&o["kp"]) {
            let lv: [(f64, &str, &'static str); 4] = [(4.0, "спокійно", "#47C97A"), (5.0, "слабка буря", "#FFD34D"), (6.0, "буря G1-G2", "#FFA23D"), (99.0, "сильна буря", "#FF5A4D")];
            for l in lv {
                if kp < l.0 {
                    self.kp = Some((format!("Kp {} · {}", num(kp, 1, true), l.1), l.2));
                    break;
                }
            }
        }
        if let Some(w) = jv_f(&o["wind"]) {
            self.wind = format!("Сонячний вітер {} км/с", w as i64);
        }
        if let Some(fc) = o["flare"].as_str() {
            let col = match fc.chars().next() {
                Some('X') | Some('M') => "#FF5A4D",
                Some('C') => "#FFD34D",
                _ => "#9FB6CC",
            };
            self.flare = Some((format!("Рентген: клас {fc}"), col));
        }
    }
    fn data_bin(&mut self, _sub: &str, bytes: Vec<u8>, _env: &mut Env) {
        if let Some(p) = jpeg_to_pixmap(&bytes) {
            self.img = Some(p);
        }
    }
    fn click(&mut self, _id: i32, env: &mut Env) {
        self.idx = (self.idx + 1) % BANDS.len();
        self.fetch_img(env);
    }
    fn content(&mut self, cv: &mut Cv, w: f32, _env: &Env) -> f32 {
        let cap = T::new(9.0).op(0.75).center();
        let kp = T::new(11.0).semi();
        let tw = T::new(10.0);
        let total = 120.0 + 2.0 + cv.line_h(&cap) + 3.0 + cv.line_h(&kp) + cv.line_h(&tw) + cv.line_h(&tw);
        if cv.dry {
            return total;
        }
        let x0 = (w - 120.0) / 2.0;
        match &self.img {
            Some(img) => cv.image(img, x0, 0.0, 120.0, 120.0, 0.0),
            None => {}
        }
        cv.hit(x0, 0.0, 120.0, 120.0, 0);
        let mut y = 122.0;
        cv.text(&cap, &format!("SDO · {}", BANDS[self.idx].1), 0.0, y, w);
        y += cv.line_h(&cap) + 3.0;
        if let Some((t, c)) = &self.kp {
            cv.text(&kp.clone().c(c), t, 0.0, y, w);
        }
        y += cv.line_h(&kp);
        cv.text(&tw, &self.wind, 0.0, y, w);
        y += cv.line_h(&tw);
        if let Some((t, c)) = &self.flare {
            cv.text(&tw.clone().c(c), t, 0.0, y, w);
        }
        total
    }
}
