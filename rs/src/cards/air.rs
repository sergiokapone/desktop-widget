// Повітря й УФ. УФ і запасні значення - Open-Meteo (модель CAMS, сітка ~11 км, без ключа).
// Якість повітря за замовчуванням - реальні датчики SaveEcoBot (api.saveecobot.com/output.json): медіана до 5 найближчих свіжих станцій у радіусі
// "airRadiusKm" (типово 5) від lat/lon; немає станцій чи мережі - модель. "airSource": "model" вимикає датчики.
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
    src: String,
    uv: String,
    uv_col: &'static str,
    model: Option<(f64, f64, f64)>, // aqi, pm2.5, pm10 з моделі
    eco: Option<(f64, f64, usize)>, // pm2.5, pm10 (медіана), кількість станцій
    eco_at: Option<DateTime<Local>>, // коли датчики відповіли востаннє
}

/// піддіапазон EAQI (2023) за концентрацією: лінійно між межами 0/20/40/60/80/100
fn sub_index(v: f64, b: [f64; 6]) -> f64 {
    let idx = [0.0, 20.0, 40.0, 60.0, 80.0, 100.0];
    for i in 1..6 {
        if v <= b[i] {
            return idx[i - 1] + (v - b[i - 1]) / (b[i] - b[i - 1]) * 20.0;
        }
    }
    100.0 + (v - b[5]) / (b[5] - b[4]) * 20.0
}

fn eaqi(pm25: f64, pm10: f64) -> f64 {
    sub_index(pm25.max(0.0), [0.0, 5.0, 15.0, 50.0, 90.0, 140.0]).max(sub_index(pm10.max(0.0), [0.0, 15.0, 45.0, 120.0, 195.0, 270.0]))
}

fn km(a: (f64, f64), b: (f64, f64)) -> f64 {
    let r = |x: f64| x.to_radians();
    let h = ((r(b.0) - r(a.0)) / 2.0).sin().powi(2) + r(a.0).cos() * r(b.0).cos() * ((r(b.1) - r(a.1)) / 2.0).sin().powi(2);
    12742.0 * h.sqrt().asin()
}

fn median(v: &mut Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 }
}

impl Air {
    /// датчики, якщо є свіжі станції поряд; інакше модель
    fn show(&mut self) {
        let (aqi, p25, p10, src) = match (self.eco, self.model) {
            (Some((a, b, n)), _) => (eaqi(a, b), a, b, format!("Датчики · {n}")),
            (None, Some((a, b, d))) => (a, b, d, "Модель".to_string()),
            _ => return,
        };
        let lv: [(f64, &str, &'static str); 6] = [(20.0, "добре", "#47C97A"), (40.0, "прийнятне", "#9BD35A"), (60.0, "помірне", "#FFD34D"), (80.0, "погане", "#FFA23D"), (100.0, "дуже погане", "#FF5A4D"), (9999.0, "небезпечне", "#C05AFF")];
        for l in lv {
            if aqi <= l.0 {
                self.num = format!("{}", aqi.round() as i64);
                self.word = l.1.into();
                self.col = l.2;
                break;
            }
        }
        self.pm = format!("PM2.5 {} · PM10 {} мкг/м³", num(p25, 1, true), num(p10, 1, true));
        self.src = src;
    }

    pub fn new() -> Air {
        Air { next: None, num: "--".into(), word: String::new(), col: "#F2F5F8", pm: String::new(), src: String::new(), uv: String::new(), uv_col: "#F2F5F8", model: None, eco: None, eco_at: None }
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
            if !env.cfg.s("airSource", "sensors").eq_ignore_ascii_case("model") {
                env.fetch("air|eco", "https://api.saveecobot.com/output.json", vec![]);
            }
        }
    }
    fn data(&mut self, sub: &str, res: Result<String, String>, env: &mut Env) {
        let Ok(t) = res else {
            if sub.is_empty() {
                self.next = Some(env.now + chrono::Duration::seconds(60));
            } else if self.eco_at.map_or(false, |t| (env.now - t).num_minutes() > 180) {
                self.eco = None; // датчики давно мовчать: краще свіжа модель, ніж старі числа
                self.show();
            }
            return;
        };
        let Ok(j) = serde_json::from_str::<Value>(&t) else { return };
        if sub == "eco" {
            // найближчі свіжі станції: медіана PM2.5 і PM10 (одиночні датчики шумлять, напр. PM10 3,9 поряд із 89,6)
            let me = (env.cfg.f("lat", 50.4501), env.cfg.f("lon", 30.5234));
            let radius = env.cfg.f("airRadiusKm", 5.0).clamp(0.5, 50.0);
            let now = chrono::Utc::now();
            let mut near: Vec<(f64, f64, Option<f64>)> = Vec::new();
            for st in j.as_array().into_iter().flatten() {
                let (Some(la), Some(lo)) = (jv_f(&st["latitude"]), jv_f(&st["longitude"])) else { continue };
                let d = km(me, (la, lo));
                if d > radius {
                    continue;
                }
                let val = |pol: &str| -> Option<f64> {
                    st["pollutants"].as_array()?.iter().find(|p| p["pol"] == pol).and_then(|p| {
                        let ts = chrono::DateTime::parse_from_rfc3339(p["time"].as_str()?).ok()?;
                        if (now - ts.with_timezone(&chrono::Utc)).num_minutes() > 180 {
                            return None;
                        }
                        jv_f(&p["value"])
                    })
                };
                if let Some(p25) = val("PM2.5") {
                    near.push((d, p25, val("PM10")));
                }
            }
            near.sort_by(|a, b| a.0.total_cmp(&b.0));
            near.truncate(5);
            if near.is_empty() {
                self.eco = None;
            } else {
                let mut p25: Vec<f64> = near.iter().map(|x| x.1).collect();
                let mut p10: Vec<f64> = near.iter().filter_map(|x| x.2).collect();
                let m25 = median(&mut p25);
                let m10 = if p10.is_empty() { m25 } else { median(&mut p10) };
                self.eco = Some((m25, m10, near.len()));
                self.eco_at = Some(env.now);
                env.log(&format!("air: {} станцій у {radius} км, PM2.5 {m25:.1}, PM10 {m10:.1}", near.len()));
            }
            self.show();
            return;
        }
        let c = &j["current"];
        self.model = match (jv_f(&c["european_aqi"]), jv_f(&c["pm2_5"]), jv_f(&c["pm10"])) {
            (Some(a), Some(b), Some(d)) => Some((a, b, d)),
            _ => self.model,
        };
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
        self.show();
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
        let pm_h = cv.line_h(&pm);
        let total = top_h + 2.0 + pm_h + 1.0 + cv.line_h(&uv);
        if cv.dry {
            return total;
        }
        cv.text(&tn, &self.num, 0.0, (top_h - num_h) / 2.0 - 4.0, num_w);
        let sy = (top_h - st_h) / 2.0;
        cv.text(&cat, if self.src.is_empty() { "Якість повітря" } else { &self.src }, num_w, sy, w - num_w);
        cv.text(&word, &self.word, num_w, sy + cv.line_h(&cat), w - num_w);
        cv.text(&pm, &self.pm, 0.0, top_h + 2.0, w);
        cv.text(&uv, &self.uv, 0.0, top_h + 2.0 + pm_h + 1.0, w);
        total
    }
}
