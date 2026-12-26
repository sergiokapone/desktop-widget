// Календар місяця: заголовок з ‹ ›, сітка 7x7, сьогодні виділено; колесо й кліки гортають місяці.
// Крапка під числом - того дня є події; унизу найближча подія (сьогодні чи завтра), якщо картку «Дата й події» приховано.
// При наведенні - сьогоднішня дата й усі події на eventsDays днів.
use crate::agenda::{day_label, hm, past, soon};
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
            // сьогодні: біла цифра на синьому в обох темах (світла тема інакше зробила б її чорною)
            let light = cv.light;
            cv.light = light && !today;
            cv.text(&t, &d.day().to_string(), x, ty, cw);
            if self.marks.contains(&d) {
                let dot = if today { "#FFFFFF" } else if in_month { "#FFB547" } else { "#80FFB547" };
                cv.circle(x + cw / 2.0, db + 2.3, 1.2, hex(dot));
            }
            cv.light = light;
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
    /// Сьогоднішнє число з днем тижня, усі події дня (минулі - тьмяні), далі найближчі дні
    fn details(&self, cv: &mut Cv, w: f32, env: &Env) -> f32 {
        const MAX: usize = 14;
        let now = env.now;
        let today = now.date_naive();
        let num_t = T::new(34.0).light().c("#7FB4E8");
        let big = T::new(14.0).semi().c("#F2F5F8");
        let sub = T::new(10.0).c("#9FB6CC");
        let day_t = T::new(10.0).semi().c("#7FB4E8");
        let ev_t = T::new(10.5).c("#E6EDF3").wrap();
        let n = now.day().to_string();
        let nx = cv.width(&num_t, &n) + 10.0;
        let head_h = cv.line_h(&num_t);
        let y0 = (head_h - cv.line_h(&big) - cv.line_h(&sub)) / 2.0;
        cv.text(&num_t, &n, 0.0, 0.0, w);
        cv.text(&big, &cap(DAYS[weekday_idx(&now)]), nx, y0, w - nx);
        cv.text(&sub, &format!("{} {}", month_name(now.month()), now.year()), nx, y0 + cv.line_h(&big), w - nx);
        cv.rect(0.0, head_h + 2.0, w, 1.0, 0.0, hex("#30FFFFFF"));
        let mut y = head_h + 7.0;
        let list = &env.agenda.list;
        if list.first().map_or(true, |e| e.date != today) {
            cv.text(&sub, "Сьогодні подій немає", 0.0, y, w);
            y += cv.line_h(&sub) + 2.0;
        }
        let mut day = today;
        let tx = 52.0; // колонка часу
        for e in list.iter().take(MAX) {
            if e.date != day {
                day = e.date;
                let wd = DAYS[day.weekday().num_days_from_sunday() as usize];
                let pre = if day == today + CDur::days(1) { "Завтра, ".to_string() + wd } else { cap(wd) };
                y += 4.0;
                cv.text(&day_t, &format!("{pre}, {} {}", day.day(), MONTHS_GEN[day.month0() as usize]), 0.0, y, w);
                y += cv.line_h(&day_t) + 1.0;
            }
            let near = soon(e, &now);
            let tm_t = T::new(10.0).semi().c(if near.is_some() { WARN } else { "#9FB6CC" });
            let op = if past(e, &now, 0) { 0.5 } else { 1.0 };
            let tm = near.or(e.time.map(hm)).unwrap_or_else(|| "•".into());
            cv.text(&tm_t.op(op), &tm, 0.0, y + 0.5, tx);
            let et = ev_t.clone().op(op);
            let h = cv.measure(&et, &e.text, w - tx).1;
            cv.text(&et, &e.text, tx, y, w - tx);
            y += h + 2.0;
        }
        if list.len() > MAX {
            cv.text(&sub.clone().right(), &format!("ще {}", list.len() - MAX), 0.0, y, w);
            y += cv.line_h(&sub);
        }
        y
    }
}
