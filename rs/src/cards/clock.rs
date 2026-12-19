// Годинник: циферблат 120x120, як у WPF-версії (кільце, 60 рисок, цифри 1-12, три стрілки).
use crate::card::*;
use crate::gfx::*;
use chrono::Timelike;

pub struct Clock;

impl Card for Clock {
    fn key(&self) -> String {
        "clock".into()
    }
    fn chrome(&self) -> Chrome {
        Chrome { pad: [0.0, 6.0, 0.0, 6.0], ..Default::default() }
    }
    fn themed(&self) -> bool {
        false
    }
    fn vcenter(&self) -> bool {
        true
    }
    fn content(&mut self, cv: &mut Cv, w: f32, env: &Env) -> f32 {
        // у горизонтальному режимі циферблат збільшено на 12 % (LayoutTransform)
        let k: f32 = if env.horiz { 1.12 } else { 1.0 };
        let size = 120.0 * k;
        if cv.dry {
            return size;
        }
        let ox = (w - size) / 2.0;
        let (cx, cy) = (ox + 60.0 * k, 60.0 * k);
        let dark = hex("#1B2733");
        cv.circle(cx, cy, 57.0 * k, hex("#F2F6FA"));
        cv.circle_line(cx, cy, 57.0 * k, hex("#7F95A8"), 2.0 * k);
        for i in 0..60 {
            let a = (i as f32 * 6.0).to_radians();
            let big = i % 5 == 0;
            let r1 = if big { 49.0 } else { 52.0 };
            cv.line(cx + 55.0 * k * a.sin(), cy - 55.0 * k * a.cos(), cx + r1 * k * a.sin(), cy - r1 * k * a.cos(), dark, (if big { 1.6 } else { 0.7 }) * k, false);
        }
        let tn = T::new(11.0 * k).semi().rgb(dark).center();
        for h in 1..=12 {
            let a = (h as f32 * 30.0).to_radians();
            cv.text(&tn, &h.to_string(), cx + 39.0 * k * a.sin() - 9.0 * k, cy - 39.0 * k * a.cos() - 9.0 * k, 18.0 * k);
        }
        let n = &env.now;
        let (hh, mm, ss) = (n.hour() % 12, n.minute(), n.second());
        let hand = |cv: &mut Cv, ang: f32, len: f32, th: f32, c: Col| {
            let a = ang.to_radians();
            let (sn, cs) = (a.sin(), a.cos());
            let p = |dx: f32, dy: f32| (cx + (dx * cs - dy * sn) * k, cy + (dx * sn + dy * cs) * k);
            let (x1, y1) = p(0.0, len * 0.18);
            let (x2, y2) = p(0.0, -len);
            cv.line(x1, y1, x2, y2, c, th * k, true);
        };
        hand(cv, (hh as f32 + mm as f32 / 60.0) * 30.0, 28.0, 3.6, dark);
        hand(cv, (mm as f32 + ss as f32 / 60.0) * 6.0, 40.0, 2.6, dark);
        let red = hex("#E5402D");
        hand(cv, ss as f32 * 6.0, 44.0, 1.2, red);
        cv.circle(cx, cy, 3.5 * k, red);
        size
    }
}
