// Календар місяця: заголовок з ‹ ›, сітка 7x7, сьогодні виділено; колесо й кліки гортають місяці.
use crate::card::*;
use crate::gfx::*;
use chrono::{Datelike, Duration as CDur, Local, NaiveDate};
use std::time::Instant;

pub struct Calendar {
    offset: i32,
    touched: Instant,
    day: NaiveDate,
}

impl Calendar {
    pub fn new() -> Calendar {
        Calendar { offset: 0, touched: Instant::now(), day: Local::now().date_naive() }
    }
    fn mv(&mut self, m: i32) {
        self.offset += m;
        self.touched = Instant::now();
    }
}

impl Card for Calendar {
    fn key(&self) -> String {
        "calendar".into()
    }
    fn chrome(&self) -> Chrome {
        Chrome { pad: [6.0, 4.0, 6.0, 4.0], ..Default::default() }
    }
    fn tick(&mut self, env: &mut Env) {
        let today = env.now.date_naive();
        if today != self.day {
            self.day = today;
            self.offset = 0;
        } else if self.offset != 0 && self.touched.elapsed().as_secs() > 45 {
            self.offset = 0;
        }
    }
    fn click(&mut self, id: i32, _env: &mut Env) {
        match id {
            0 => self.mv(-1),
            1 => self.mv(1),
            2 => {
                self.offset = 0;
            }
            _ => {}
        }
    }
    fn wheel(&mut self, delta: i32, _env: &mut Env) {
        self.mv(if delta > 0 { -1 } else { 1 });
    }
    fn content(&mut self, cv: &mut Cv, w: f32, env: &Env) -> f32 {
        let arrow = T::new(17.0).bold().c("#7FB4E8").center();
        let head_t = T::new(11.0).semi().center();
        let hz = env.horiz;
        let day_t = T::new(if hz { 9.5 } else { 10.0 });
        let hd_t = T::new(9.0).semi().c("#7FB4E8").center();
        // шапка: ‹ та › по краях, мінус 4 зверху й 2 знизу (як Margin 0,-4,0,-2)
        let arrow_h = cv.line_h(&arrow) - 6.0;
        let head_row = arrow_h.max(cv.line_h(&head_t)) + 2.0;
        // рядок сітки: висота найвищої комірки (день: текст + padding 1+1 + margin 1+1)
        let cell_h = if hz { cv.line_h(&day_t).max(cv.line_h(&hd_t)) } else { (cv.line_h(&day_t) + 4.0).max(cv.line_h(&hd_t) + 1.0) };
        let total = head_row + cell_h * 7.0;
        if cv.dry {
            return total;
        }
        let now = env.now.date_naive();
        let view = NaiveDate::from_ymd_opt(now.year(), now.month(), 1).unwrap();
        let mut y = view.year() * 12 + view.month() as i32 - 1 + self.offset;
        let (vy, vm) = (y.div_euclid(12), (y.rem_euclid(12) + 1) as u32);
        y = vy;
        let view = NaiveDate::from_ymd_opt(y, vm, 1).unwrap();
        // шапка
        cv.text(&arrow, "‹", 0.0, -4.0, 24.0);
        cv.text(&head_t, &format!("{} {}", month_name(vm), vy), 24.0, (head_row - 2.0 - cv.line_h(&head_t)) / 2.0, w - 48.0);
        cv.text(&arrow, "›", w - 24.0, -4.0, 24.0);
        cv.hit(0.0, 0.0, 24.0, head_row, 0);
        cv.hit(w - 24.0, 0.0, 24.0, head_row, 1);
        cv.hit(24.0, 0.0, w - 48.0, head_row, 2);
        let cw = w / 7.0;
        let gy = head_row;
        for (i, d) in ["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Нд"].iter().enumerate() {
            cv.text(&hd_t, d, i as f32 * cw, gy, cw);
        }
        let start = view - CDur::days(view.weekday().num_days_from_monday() as i64);
        for i in 0..42 {
            let d = start + CDur::days(i);
            let (col, row) = ((i % 7) as f32, (i / 7 + 1) as f32);
            let in_month = d.month() == view.month();
            let today = d == now;
            let c = if today {
                "#FFFFFF"
            } else if !in_month {
                "#5D6C7A"
            } else if d.weekday().num_days_from_monday() >= 5 {
                "#FF8A7A"
            } else {
                "#E6EDF3"
            };
            let x = col * cw;
            let y0 = gy + row * cell_h;
            if today {
                if hz {
                    cv.rect(x + 1.0, y0, cw - 2.0, cell_h, 4.0, hex("#2B7FD8"));
                } else {
                    cv.rect(x + 1.0, y0 + 1.0, cw - 2.0, cell_h - 2.0, 4.0, hex("#2B7FD8"));
                }
            }
            let mut t = day_t.clone().c(c).center();
            if today {
                t = t.bold();
            }
            let th = cv.line_h(&t);
            // сьогодні: біла цифра на синьому в обох темах (світла тема інакше зробила б її чорною)
            let light = cv.light;
            cv.light = light && !today;
            cv.text(&t, &d.day().to_string(), x, y0 + (cell_h - th) / 2.0, cw);
            cv.light = light;
        }
        total
    }
}
