// Календар місяця: заголовок з ‹ ›, сітка 7x7, сьогодні виділено; колесо й кліки гортають місяці.
// Крапка під числом - того дня є події; унизу найближча подія (сьогодні чи завтра), якщо картку «Дата й події» приховано.
// При наведенні поруч з'являється картка «Дата й події» такого самого розміру.
use crate::agenda::day_label;
use crate::card::*;
use crate::gfx::*;
use chrono::{Datelike, Duration as CDur, Local, NaiveDate};
use std::collections::HashSet;
use std::time::Instant;

pub struct Calendar {
    offset: i32,
    touched: Instant,
    day: NaiveDate,
    marks: HashSet<NaiveDate>,             // дні з подіями у видимій сітці
    marks_for: Option<(NaiveDate, u32)>, // перший день сітки й версія подій, для яких пораховано marks
}

impl Calendar {
    pub fn new() -> Calendar {
        Calendar { offset: 0, touched: Instant::now(), day: Local::now().date_naive(), marks: HashSet::new(), marks_for: None }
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
        let grid_h = head_row + cell_h * 7.0;
        let next = if env.cfg.show("date") { None } else { env.agenda.next(&env.now) };
        let ev_t = T::new(10.0).trim();
        let total = grid_h + if next.is_some() { 5.0 + cv.line_h(&ev_t) } else { 0.0 };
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
        if self.marks_for != Some((start, env.agenda.ver)) {
            self.marks = env.agenda.range(start, 42).iter().map(|e| e.date).collect();
            self.marks_for = Some((start, env.agenda.ver));
        }
        // напис поверх виділення «сьогодні»: у власній палітрі контрастний до акценту
        let on_today = if cv.pal.map_or(false, |p| p.on_accent()[0] < 128) { "#14181D" } else { "#FFFFFF" };
        for i in 0..42 {
            let d = start + CDur::days(i);
            let (col, row) = ((i % 7) as f32, (i / 7 + 1) as f32);
            let in_month = d.month() == view.month();
            let today = d == now;
            let c = if today {
                on_today
            } else if !in_month {
                "#5D6C7A"
            } else if d.weekday().num_days_from_monday() >= 5 {
                "#FF8A7A"
            } else {
                "#E6EDF3"
            };
            let x = col * cw;
            let y0 = gy + row * cell_h;
            let mut t = day_t.clone().c(c).center();
            if today {
                t = t.bold();
            }
            let ty = y0 + (cell_h - cv.line_h(&t)) / 2.0;
            let (dt, db) = cv.digits_y(&t, ty);
            if today {
                // поля над і під цифрами однакові й у цілих пікселях (по висоті рядка цифри стояли нижче середини)
                let pad = ((cell_h - if hz { 0.0 } else { 2.0 } - (db - dt)) / 2.0 * cv.s).round() / cv.s;
                cv.rect(x + 1.0, dt - pad, cw - 2.0, db - dt + 2.0 * pad, 4.0, hex("#2B7FD8"));
            }
            // сьогодні: цифра на виділенні не перефарбовується (інакше світла тема зробила б білу чорною)
            let recolor = cv.recolor;
            cv.recolor = recolor && !today;
            cv.text(&t, &d.day().to_string(), x, ty, cw);
            if self.marks.contains(&d) {
                let dot = if today { on_today } else if in_month { "#FFB547" } else { "#80FFB547" };
                cv.circle(x + cw / 2.0, db + 2.3, 1.2, hex(dot));
            }
            cv.recolor = recolor;
        }
        if let Some(e) = next {
            cv.rect(2.0, grid_h + 2.0, w - 4.0, 1.0, 0.0, hex("#30FFFFFF"));
            let lbl = T::new(10.0).semi().c("#7FB4E8");
            let l = day_label(e, &env.now);
            let head = if l.is_empty() { "• ".to_string() } else { format!("{l} ") };
            let hw = cv.width(&lbl, &head);
            cv.text(&lbl, &head, 2.0, grid_h + 5.0, w - 4.0);
            cv.text(&ev_t, &e.text, 2.0 + hw, grid_h + 5.0, w - 4.0 - hw);
        }
        total
    }
    fn details_twin(&self) -> bool {
        true
    }
    /// Вигляд картки «Дата й події»; подій - скільки влізе у висоту календаря
    fn details(&self, cv: &mut Cv, w: f32, env: &Env) -> f32 {
        super::date::draw(cv, w, env, None)
    }
}
