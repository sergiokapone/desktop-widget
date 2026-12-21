// Картка дати: біла шапка з днем тижня, синій градієнт із числом, місяцем і списком подій (events.txt + iCal).
use crate::card::*;
use crate::events::*;
use crate::gfx::*;
use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, Timelike};
use std::time::Instant;

#[allow(dead_code)]
pub struct DateCard {
    texts: Vec<String>, // iCal-тексти за індексом календаря
    list: Vec<Ev>,
    list_at: Option<Instant>,
    next_fetch: Option<DateTime<Local>>,
    dirty: bool,
}

impl DateCard {
    pub fn new(env: &Env) -> DateCard {
        let n = env.cfg.strs("calendars").len();
        let mut texts = vec![String::new(); n];
        for i in 0..n {
            if let Ok(t) = std::fs::read_to_string(env.cache.join(format!("ics-{i}.txt"))) {
                texts[i] = t;
            }
        }
        DateCard { texts, list: vec![], list_at: None, next_fetch: None, dirty: true }
    }

    fn rebuild(&mut self, env: &Env) {
        let now = env.now;
        let from = now.date_naive();
        let days = env.cfg.i("eventsDays", 7).max(1);
        let mut all: Vec<Ev> = Vec::new();
        for t in &self.texts {
            if !t.is_empty() {
                all.extend(ics_events(t, from, days));
            }
        }
        if let Ok(t) = std::fs::read_to_string(env.root.join("events.txt")) {
            all.extend(txt_events(&t, from, days));
        }
        let tod = now.time();
        all.retain(|e| !(e.date == from && e.time.map_or(false, |t| (tod - t).num_minutes() > 60)));
        all.sort_by_key(|e| (e.date, e.time.map(|t| t.num_seconds_from_midnight() as i64).unwrap_or(-1)));
        self.list = all;
        self.list_at = Some(Instant::now());
    }
}

fn day_label(e: &Ev, today: NaiveDate, now: chrono::NaiveTime) -> String {
    // подія сьогодні скоро: «за 25 хв» замість години
    if let (true, Some(t)) = (e.date == today, e.time) {
        let m = (t - now).num_minutes();
        if (1..=90).contains(&m) {
            return format!("за {m} хв");
        }
    }
    let dl = if e.date == today {
        String::new()
    } else if e.date == today + Duration::days(1) {
        "завтра".to_string()
    } else {
        format!("{} {:02}.{:02}", DAYS_SHORT[e.date.weekday().num_days_from_sunday() as usize].to_lowercase(), e.date.day(), e.date.month())
    };
    let tm = e.time.map(|t| format!("{:02}:{:02}", t.hour(), t.minute())).unwrap_or_default();
    [dl, tm].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
}

impl Card for DateCard {
    fn key(&self) -> String {
        "date".into()
    }
    fn themed(&self) -> bool {
        false
    }
    fn chrome(&self) -> Chrome {
        Chrome { pad: [0.0; 4], border: 0.0, plain: true, bg: None }
    }
    fn refresh(&mut self) {
        self.next_fetch = None;
    }
    fn tick(&mut self, env: &mut Env) {
        if self.next_fetch.map_or(true, |n| env.now >= n) {
            for (i, src) in env.cfg.strs("calendars").iter().enumerate() {
                if src.starts_with("http") {
                    env.fetch(&format!("date|ics:{i}"), src, vec![]);
                } else if let Ok(t) = std::fs::read_to_string(src) {
                    if i < self.texts.len() {
                        self.texts[i] = t;
                    }
                }
            }
            self.next_fetch = Some(env.now + Duration::seconds((env.cfg.f("eventsMinutes", 15.0) * 60.0) as i64));
            self.list_at = None;
        }
        if self.list_at.map_or(true, |t| t.elapsed().as_secs() >= 60) {
            self.rebuild(env);
        }
    }
    fn data(&mut self, sub: &str, res: Result<String, String>, env: &mut Env) {
        let Some(i) = sub.strip_prefix("ics:").and_then(|x| x.parse::<usize>().ok()) else { return };
        match res {
            Ok(t) if t.contains("BEGIN:VCALENDAR") => {
                let _ = std::fs::write(env.cache.join(format!("ics-{i}.txt")), &t);
                if i < self.texts.len() {
                    self.texts[i] = t;
                }
                self.list_at = None;
            }
            Ok(_) => env.log("events: відповідь не схожа на iCal (перевірте посилання)"),
            Err(e) => env.log(&format!("events: {e}")),
        }
    }
    fn content(&mut self, cv: &mut Cv, w: f32, env: &Env) -> f32 {
        let now = env.now;
        let today = now.date_naive();
        let tn = T::new(13.0).semi().c("#C0392B").center();
        let top_h = cv.line_h(&tn) + 8.0;
        let num_t = T::new(50.0).light().center();
        let my_t = T::new(11.0).center();
        let ev_t = T::new(10.0);
        let max = {
            let m = env.cfg.i("eventsMax", 0);
            if m > 0 { m as usize } else if env.horiz { 3 } else { 4 }
        };
        // висота списку подій
        let ev_lh = cv.line_h(&ev_t);
        let mut ev_h = 0.0;
        let shown: Vec<&Ev> = self.list.iter().take(max).collect();
        if self.list.is_empty() {
            ev_h += cv.line_h(&T::new(10.0));
        } else {
            ev_h += ev_lh * shown.len() as f32;
            if self.list.len() > max {
                ev_h += cv.line_h(&T::new(9.0));
            }
        }
        let num_h = cv.line_h(&num_t) - 6.0;
        let mut bot_h = num_h + cv.line_h(&my_t) + 5.0 + 1.0 + 3.0 + ev_h + 5.0;
        let total = top_h + bot_h;
        if cv.dry {
            return total;
        }
        // у ряду вищої висоти градієнт заповнює всю картку
        bot_h += (cv.fill_h - total).max(0.0);
        cv.rect4(0.0, 0.0, w, top_h, [10.0, 10.0, 0.0, 0.0], hex("#F4F7FA"));
        cv.text(&tn, DAYS[weekday_idx(&now)], 0.0, 4.0, w);
        cv.vgrad(0.0, top_h, w, bot_h, [0.0, 0.0, 10.0, 10.0], hex("#3C97EA"), hex("#1F6BC0"));
        let mut y = top_h;
        cv.text(&num_t, &now.day().to_string(), 0.0, y - 2.0, w);
        y += num_h;
        cv.text(&my_t, &format!("{} {}", month_name(now.month()), now.year()), 0.0, y, w);
        y += cv.line_h(&my_t) + 5.0;
        cv.rect(10.0, y, w - 20.0, 1.0, 0.0, hex("#40FFFFFF"));
        y += 1.0 + 3.0;
        let (ex, ew) = (8.0, w - 16.0);
        if self.list.is_empty() {
            cv.text(&T::new(10.0).c("#CFE6FF").op(0.7).center(), "Подій немає", ex, y, ew);
        } else {
            let lbl = T::new(10.0).semi().c("#BFE0FF");
            for e in &shown {
                let l = day_label(e, today, now.time());
                let head = if l.is_empty() { "• ".to_string() } else { format!("{l} ") };
                let hw = cv.width(&lbl, &head);
                cv.text(&lbl, &head, ex, y, ew);
                cv.text(&ev_t.clone().trim(), &e.text, ex + hw, y, ew - hw);
                y += ev_lh;
            }
            if self.list.len() > max {
                cv.text(&T::new(9.0).c("#BFE0FF").op(0.7).right(), &format!("ще {}", self.list.len() - max), ex, y, ew);
            }
        }
        total
    }
}
