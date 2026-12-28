// Місяць і тривалість дня: фаза рахується локально, схід/захід із прогнозу погоди
use crate::card::*;
use crate::gfx::*;
use chrono::{Duration, Local, TimeZone};

pub struct Moon;

const SYN: f64 = 29.530588853; // синодичний місяць, днів

fn phase() -> (f64, f64) {
    let unix = chrono::Utc::now().timestamp_millis() as f64 / 1000.0;
    let jd = unix / 86400.0 + 2440587.5;
    let mut age = (jd - 2451550.1) % SYN;
    if age < 0.0 {
        age += SYN;
    }
    (age, age / SYN)
}

/// Назва фази за віком Місяця в днях: вісім рівних проміжків із серединами в новому місяці, чвертях і повні
fn phase_name(age: f64) -> &'static str {
    ["Новий місяць", "Молодий серп", "Перша чверть", "Зростаючий", "Повний місяць", "Спадний", "Остання чверть", "Старий серп"][(age / SYN * 8.0).round() as usize % 8]
}

impl Card for Moon {
    fn key(&self) -> String {
        "moon".into()
    }
    fn title(&self) -> Option<String> {
        Some("Місяць і день".into())
    }
    fn vcenter(&self) -> bool {
        true
    }
    fn content(&mut self, cv: &mut Cv, w: f32, env: &Env) -> f32 {
        let (age, p) = phase();
        let ill = (1.0 - (2.0 * std::f64::consts::PI * p).cos()) / 2.0;
        let name = phase_name(age);
        // тривалість дня й час до сходу/заходу
        let mut day = String::new();
        if let Some(s) = &env.wx_sun {
            if let (Some(sr), Some(ss)) = (s.sunrise.first(), s.sunset.first()) {
                let (sr, ss) = (Local.from_local_datetime(sr).single(), Local.from_local_datetime(ss).single());
                if let (Some(sr), Some(ss)) = (sr, ss) {
                    let len = ss - sr;
                    day = format!("День {} год {:02} хв", len.num_hours(), len.num_minutes() % 60);
                    let now = env.now;
                    if now < sr {
                        day += &format!("\nдо сходу {}", fmt_span((sr - now).num_seconds() as f64 / 60.0).unwrap_or_default());
                    } else if now < ss {
                        day += &format!("\nдо заходу {}", fmt_span((ss - now).num_seconds() as f64 / 60.0).unwrap_or_default());
                    } else if let Some(sr2) = s.sunrise.get(1).and_then(|d| Local.from_local_datetime(d).single()) {
                        day += &format!("\nдо сходу {}", fmt_span((sr2 - now).num_seconds() as f64 / 60.0).unwrap_or_default());
                    }
                }
            }
        }
        let tn = T::new(10.5).semi().wrap();
        let tp = T::new(9.5).op(0.8);
        let td = T::new(9.5).op(0.9);
        let text_w = w - 48.0;
        let st_h = cv.measure(&tn, name, text_w).1 + cv.line_h(&tp);
        let top_h = 40.0f32.max(st_h);
        let day_h = if day.is_empty() { cv.line_h(&td) } else { cv.measure(&td, &day, w).1 };
        let total = top_h + 4.0 + day_h;
        if cv.dry {
            return total;
        }
        let cy = top_h / 2.0;
        // диск і освітлена частина (полігон за формулою з WPF-версії)
        // кольори диска власні для кожної теми: автоматична інверсія зробила б освітлену частину чорною
        let light = std::mem::replace(&mut cv.recolor, false);
        cv.circle(20.0, cy, 17.5, hex("#2B3645"));
        cv.circle_line(20.0, cy, 17.5, hex("#4A5C70"), 1.0);
        let cosv = (2.0 * std::f64::consts::PI * p).cos();
        let rx = (18.0 * cosv.abs()).max(0.01) as f32;
        let (s1, s2): (f32, f32) = if p < 0.5 { (1.0, if p < 0.25 { 1.0 } else { -1.0 }) } else { (-1.0, if p > 0.75 { -1.0 } else { 1.0 }) };
        let mut pts = Vec::new();
        for i in 0..=36 {
            let u = std::f32::consts::PI * i as f32 / 36.0;
            pts.push((20.0 + s1 * 18.0 * u.sin(), cy - 18.0 * u.cos()));
        }
        for i in 0..=36 {
            let v = std::f32::consts::PI * (1.0 - i as f32 / 36.0);
            pts.push((20.0 + s2 * rx * v.sin(), cy - 18.0 * v.cos()));
        }
        cv.poly_fill(&pts, hex(if light { "#F4D88A" } else { "#E8EEF5" }));
        if light {
            cv.circle_line(20.0, cy, 17.5, hex("#8A97A6"), 1.0);
        }
        cv.recolor = light;
        let ty = (top_h - st_h) / 2.0;
        let h1 = cv.text(&tn, name, 48.0, ty, text_w);
        cv.text(&tp, &format!("Освітлено {}%", (ill * 100.0).round() as i64), 48.0, ty + h1, text_w);
        cv.text(&td, &day, 0.0, top_h + 4.0, w);
        let _ = Duration::zero();
        total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_in_order() {
        // чверть - це 7,4 і 22,1 дня, повня - 14,8
        let n = |a: f64| phase_name(a);
        assert_eq!([n(0.0), n(7.4), n(14.8), n(22.1), n(29.4)], ["Новий місяць", "Перша чверть", "Повний місяць", "Остання чверть", "Новий місяць"]);
        assert_eq!([n(3.7), n(11.0), n(18.4), n(25.8)], ["Молодий серп", "Зростаючий", "Спадний", "Старий серп"]);
    }
}
