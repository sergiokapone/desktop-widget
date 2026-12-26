// Спільні події для карток «Календар» і «Дата»: events.txt + iCal. Живе в Env, тож працює й тоді, коли картку дати приховано.
use crate::card::*;
use crate::events::*;
use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, NaiveTime, Timelike};
use std::time::Instant;

pub struct Agenda {
    texts: Vec<String>, // iCal-тексти за індексом календаря
    txt: String,        // вміст events.txt
    /// від сьогодні на eventsDays днів, за часом; разом із тим, що сьогодні вже минуло
    pub list: Vec<Ev>,
    list_at: Option<Instant>,
    list_day: Option<NaiveDate>,
    next_fetch: Option<DateTime<Local>>,
    pub ver: u32, // змінюється разом із джерелами: картка календаря перераховує позначки днів
}

impl Agenda {
    pub fn new() -> Agenda {
        Agenda { texts: vec![], txt: String::new(), list: vec![], list_at: None, list_day: None, next_fetch: None, ver: 0 }
    }

    pub fn refresh(&mut self) {
        self.next_fetch = None;
    }

    pub fn tick(&mut self, env: &Env) {
        let srcs = env.cfg.strs("calendars");
        if self.texts.len() != srcs.len() {
            self.texts = (0..srcs.len()).map(|i| std::fs::read_to_string(env.cache.join(format!("ics-{i}.txt"))).unwrap_or_default()).collect();
            self.ver += 1;
            self.list_at = None;
        }
        if self.next_fetch.map_or(true, |n| env.now >= n) {
            for (i, src) in srcs.iter().enumerate() {
                if src.starts_with("http") {
                    env.fetch(&format!("events|ics:{i}"), src, vec![]);
                } else if let Ok(t) = std::fs::read_to_string(src) {
                    self.set(i, t);
                }
            }
            self.next_fetch = Some(env.now + Duration::seconds((env.cfg.f("eventsMinutes", 15.0) * 60.0) as i64));
            self.list_at = None;
        }
        let today = env.now.date_naive();
        if self.list_day != Some(today) || self.list_at.map_or(true, |t| t.elapsed().as_secs() >= 60) {
            let txt = std::fs::read_to_string(env.root.join("events.txt")).unwrap_or_default();
            if txt != self.txt {
                self.txt = txt;
                self.ver += 1;
            }
            self.list = self.range(today, env.cfg.i("eventsDays", 7).max(1));
            self.list_at = Some(Instant::now());
            self.list_day = Some(today);
        }
    }

    fn set(&mut self, i: usize, t: String) {
        if let Some(x) = self.texts.get_mut(i).filter(|x| **x != t) {
            *x = t;
            self.ver += 1;
            self.list_at = None;
        }
    }

    pub fn data(&mut self, sub: &str, res: Result<String, String>, env: &Env) {
        let Some(i) = sub.strip_prefix("ics:").and_then(|x| x.parse::<usize>().ok()) else { return };
        match res {
            Ok(t) if t.contains("BEGIN:VCALENDAR") => {
                let _ = std::fs::write(env.cache.join(format!("ics-{i}.txt")), &t);
                self.set(i, t);
            }
            Ok(_) => env.log("events: відповідь не схожа на iCal (перевірте посилання)"),
            Err(e) => env.log(&format!("events: {e}")),
        }
    }

    /// Усі події за days днів від from, за датою й часом (на весь день - першими)
    pub fn range(&self, from: NaiveDate, days: i64) -> Vec<Ev> {
        let mut all: Vec<Ev> = self.texts.iter().filter(|t| !t.is_empty()).flat_map(|t| ics_events(t, from, days)).collect();
        all.extend(txt_events(&self.txt, from, days));
        all.sort_by_key(|e| (e.date, e.time.map(|t| t.num_seconds_from_midnight() as i64).unwrap_or(-1)));
        all
    }

    /// Що ще попереду: сьогоднішні зникають за годину після початку
    pub fn upcoming(&self, now: &DateTime<Local>) -> Vec<&Ev> {
        self.list.iter().filter(|e| !past(e, now, 60)).collect()
    }

    /// Одна подія для рядка в календарі (сьогодні чи завтра): спершу найближча сьогоднішня з часом, що ще не почалася,
    /// інакше подія на весь день заступила б «за 25 хв»
    pub fn next(&self, now: &DateTime<Local>) -> Option<&Ev> {
        let today = now.date_naive();
        let up = self.upcoming(now);
        up.iter().find(|e| e.date == today && e.time.is_some() && !past(e, now, 0)).or(up.first()).copied().filter(|e| e.date <= today + Duration::days(1))
    }
}

/// Подія почалася понад mins хвилин тому
pub fn past(e: &Ev, now: &DateTime<Local>, mins: i64) -> bool {
    let today = now.date_naive();
    e.date < today || (e.date == today && e.time.map_or(false, |t| (now.time() - t).num_minutes() > mins))
}

/// Подія сьогодні скоро: «за 25 хв» замість години
pub fn soon(e: &Ev, now: &DateTime<Local>) -> Option<String> {
    let t = e.time.filter(|_| e.date == now.date_naive())?;
    let m = (t - now.time()).num_minutes();
    (1..=90).contains(&m).then(|| format!("за {m} хв"))
}

pub fn day_label(e: &Ev, now: &DateTime<Local>) -> String {
    if let Some(s) = soon(e, now) {
        return s;
    }
    let today = now.date_naive();
    let dl = if e.date == today {
        String::new()
    } else if e.date == today + Duration::days(1) {
        "завтра".to_string()
    } else {
        format!("{} {:02}.{:02}", DAYS_SHORT[e.date.weekday().num_days_from_sunday() as usize].to_lowercase(), e.date.day(), e.date.month())
    };
    let tm = e.time.map(hm).unwrap_or_default();
    [dl, tm].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
}

pub fn hm(t: NaiveTime) -> String {
    format!("{:02}:{:02}", t.hour(), t.minute())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn today_events_fade_but_stay_in_list() {
        let now = Local.with_ymd_and_hms(2026, 12, 26, 12, 0, 0).unwrap();
        let mut a = Agenda::new();
        a.txt = "2026-12-26 09:00 a\n2026-12-26 11:30 b\n2026-12-26 12:25 c\n2026-12-27 10:00 d\n12-26 e\n2026-12-29 f\n".into();
        a.list = a.range(now.date_naive(), 7);
        let t = |v: Vec<&Ev>| v.iter().map(|e| e.text.clone()).collect::<String>();
        assert_eq!(t(a.list.iter().collect()), "eabcdf");
        assert_eq!(t(a.upcoming(&now)), "ebcdf");
        assert_eq!(a.next(&now).unwrap().text, "c");
        let at = |d, h| Local.with_ymd_and_hms(2026, 12, d, h, 0, 0).unwrap();
        assert_eq!(a.next(&at(26, 20)).unwrap().text, "e");
        assert_eq!(a.next(&at(27, 9)).unwrap().text, "d");
        assert!(a.next(&at(27, 12)).is_none());
        let l: Vec<String> = a.list.iter().map(|e| day_label(e, &now)).collect();
        assert_eq!(l, ["", "09:00", "11:30", "за 25 хв", "завтра 10:00", "вт 29.12"]);
    }
}
