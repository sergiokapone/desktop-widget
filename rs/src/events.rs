// Події: локальний events.txt і iCal (Google Календар): розбір, повторення RRULE, відбір на N днів.
use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug)]
pub struct Ev {
    pub date: NaiveDate,
    pub time: Option<NaiveTime>,
    pub text: String,
}

fn wd_num(s: &str) -> Option<u32> {
    // 0 = неділя
    Some(match s {
        "Нд" | "Sun" => 0,
        "Пн" | "Mon" => 1,
        "Вт" | "Tue" => 2,
        "Ср" | "Wed" => 3,
        "Чт" | "Thu" => 4,
        "Пт" | "Fri" => 5,
        "Сб" | "Sat" => 6,
        _ => return None,
    })
}

fn parse_hm(s: &str) -> Option<NaiveTime> {
    let (h, m) = s.split_once(':')?;
    NaiveTime::from_hms_opt(h.parse().ok()?, m.parse().ok()?, 0)
}

pub fn txt_events(text: &str, from: NaiveDate, days: i64) -> Vec<Ev> {
    let mut res = Vec::new();
    for raw in text.lines() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let toks: Vec<&str> = line.splitn(3, char::is_whitespace).collect();
        // варіант 1: [рік-]мм-дд [гг:хх] текст
        let dparts: Vec<&str> = toks[0].split('-').collect();
        let all_num = !dparts.is_empty() && dparts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
        let mut matcher: Option<Box<dyn Fn(NaiveDate) -> bool>> = None;
        let mut time = None;
        let mut text = String::new();
        if all_num && (dparts.len() == 2 || (dparts.len() == 3 && dparts[0].len() == 4)) {
            let (y, mo, dd) = if dparts.len() == 3 { (dparts[0].parse::<i32>().ok(), dparts[1].parse::<u32>().unwrap_or(0), dparts[2].parse::<u32>().unwrap_or(0)) } else { (None, dparts[0].parse::<u32>().unwrap_or(0), dparts[1].parse::<u32>().unwrap_or(0)) };
            let rest = line[toks[0].len()..].trim();
            let (tm, tx) = match rest.split_once(char::is_whitespace) {
                Some((a, b)) if parse_hm(a).is_some() => (parse_hm(a), b.trim()),
                _ => (None, rest),
            };
            if tx.is_empty() {
                continue;
            }
            time = tm;
            text = tx.to_string();
            matcher = Some(Box::new(move |d: NaiveDate| d.month() == mo && d.day() == dd && y.map_or(true, |y| d.year() == y)));
        } else if let Some(dow) = wd_num(toks[0]) {
            let rest = line[toks[0].len()..].trim();
            let (tm, tx) = match rest.split_once(char::is_whitespace) {
                Some((a, b)) if parse_hm(a).is_some() => (parse_hm(a), b.trim()),
                _ => (None, rest),
            };
            if tx.is_empty() {
                continue;
            }
            time = tm;
            text = tx.to_string();
            matcher = Some(Box::new(move |d: NaiveDate| d.weekday().num_days_from_sunday() == dow));
        }
        if let Some(m) = matcher {
            for i in 0..days {
                let d = from + Duration::days(i);
                if m(d) {
                    res.push(Ev { date: d, time, text: text.clone() });
                }
            }
        }
    }
    res
}

#[derive(Clone, Copy)]
struct IcsDt {
    dt: NaiveDateTime,
    all_day: bool,
}

fn ics_date(params: &str, v: &str) -> Option<IcsDt> {
    let v = v.trim();
    if v.len() == 8 && v.chars().all(|c| c.is_ascii_digit()) {
        let d = NaiveDate::parse_from_str(v, "%Y%m%d").ok()?;
        return Some(IcsDt { dt: d.and_hms_opt(0, 0, 0)?, all_day: true });
    }
    let z = v.ends_with('Z');
    let raw = v.trim_end_matches('Z');
    let ndt = NaiveDateTime::parse_from_str(raw, "%Y%m%dT%H%M%S").ok()?;
    let _ = params; // TZID трактуємо як місцевий час (для Києва збігається)
    let dt = if z { Utc.from_utc_datetime(&ndt).with_timezone(&Local).naive_local() } else { ndt };
    Some(IcsDt { dt, all_day: false })
}

type Rule = HashMap<String, String>;

fn dow_code(d: NaiveDate) -> &'static str {
    ["SU", "MO", "TU", "WE", "TH", "FR", "SA"][d.weekday().num_days_from_sunday() as usize]
}

fn rule_base(start: NaiveDate, rule: &Rule, d: NaiveDate) -> bool {
    if d < start {
        return false;
    }
    if let Some(u) = rule.get("UNTIL") {
        if let Some(u) = ics_date("", u) {
            if d > u.dt.date() {
                return false;
            }
        }
    }
    let int: i64 = rule.get("INTERVAL").and_then(|x| x.parse().ok()).unwrap_or(1).max(1);
    match rule.get("FREQ").map(|s| s.as_str()) {
        Some("DAILY") => (d - start).num_days() % int == 0,
        Some("WEEKLY") => {
            let days: Vec<String> = match rule.get("BYDAY") {
                Some(b) => b.split(',').map(|x| x.chars().filter(|c| c.is_ascii_uppercase()).collect()).collect(),
                None => vec![dow_code(start).to_string()],
            };
            let w0 = start - Duration::days(start.weekday().num_days_from_monday() as i64);
            let w1 = d - Duration::days(d.weekday().num_days_from_monday() as i64);
            ((w1 - w0).num_days() / 7) % int == 0 && days.iter().any(|c| c == dow_code(d))
        }
        Some("MONTHLY") => (((d.year() - start.year()) * 12 + d.month() as i32 - start.month() as i32) as i64) % int == 0 && d.day() == start.day(),
        Some("YEARLY") => ((d.year() - start.year()) as i64) % int == 0 && d.month() == start.month() && d.day() == start.day(),
        _ => false,
    }
}

fn rule_day(start: NaiveDate, rule: &Rule, d: NaiveDate) -> bool {
    if !rule_base(start, rule, d) {
        return false;
    }
    if let Some(cnt) = rule.get("COUNT").and_then(|x| x.parse::<i64>().ok()) {
        let int: i64 = rule.get("INTERVAL").and_then(|x| x.parse().ok()).unwrap_or(1).max(1);
        match rule.get("FREQ").map(|s| s.as_str()) {
            Some("DAILY") => return (d - start).num_days() / int + 1 <= cnt,
            Some("MONTHLY") => return (((d.year() - start.year()) * 12 + d.month() as i32 - start.month() as i32) as i64) / int + 1 <= cnt,
            Some("YEARLY") => return (d.year() - start.year()) as i64 / int + 1 <= cnt,
            _ => {}
        }
        let (mut n, mut x) = (0, start);
        for _ in 0..4000 {
            if x > d {
                break;
            }
            if rule_base(start, rule, x) {
                n += 1;
                if n > cnt {
                    return false;
                }
            }
            x += Duration::days(1);
        }
        return n <= cnt;
    }
    true
}

pub fn ics_events(text: &str, from: NaiveDate, days: i64) -> Vec<Ev> {
    let unfolded = text.replace("\r\n ", "").replace("\r\n\t", "").replace("\n ", "").replace("\n\t", "");
    let mut res = Vec::new();
    let mut ev: Option<(Option<IcsDt>, Option<IcsDt>, String, String, Option<Rule>, HashSet<NaiveDate>)> = None;
    let mut in_alarm = false;
    for line in unfolded.lines() {
        let line = line.trim_end_matches('\r');
        if line == "BEGIN:VEVENT" {
            ev = Some((None, None, String::new(), String::new(), None, HashSet::new()));
            in_alarm = false;
            continue;
        }
        if line == "END:VEVENT" {
            if let Some((start, end, summary, status, rule, ex)) = ev.take() {
                if let (Some(st), false, true) = (start, summary.is_empty(), status != "CANCELLED") {
                    for i in 0..days {
                        let d = from + Duration::days(i);
                        let hit = if let Some(r) = &rule {
                            rule_day(st.dt.date(), r, d) && !ex.contains(&d)
                        } else if st.all_day {
                            let end_d = match end {
                                Some(e) if e.all_day => e.dt.date(),
                                _ => st.dt.date() + Duration::days(1),
                            };
                            d >= st.dt.date() && d < end_d
                        } else {
                            d == st.dt.date()
                        };
                        if hit {
                            res.push(Ev { date: d, time: if st.all_day { None } else { Some(st.dt.time()) }, text: summary.clone() });
                        }
                    }
                }
            }
            in_alarm = false;
            continue;
        }
        let Some(e) = ev.as_mut() else { continue };
        if line == "BEGIN:VALARM" {
            in_alarm = true;
            continue;
        }
        if line == "END:VALARM" {
            in_alarm = false;
            continue;
        }
        if in_alarm {
            continue;
        }
        let Some(colon) = line.find(':') else { continue };
        let (head, val) = (&line[..colon], &line[colon + 1..]);
        let (name, params) = match head.find(';') {
            Some(p) => (&head[..p], &head[p..]),
            None => (head, ""),
        };
        match name.to_uppercase().as_str() {
            "DTSTART" => e.0 = ics_date(params, val),
            "DTEND" => e.1 = ics_date(params, val),
            "SUMMARY" => e.2 = val.replace("\\n", " ").replace("\\N", " ").replace("\\,", ",").replace("\\;", ";").replace("\\\\", "\\").trim().to_string(),
            "STATUS" => e.3 = val.trim().to_string(),
            "RRULE" => {
                let mut r = Rule::new();
                for p in val.split(';') {
                    if let Some((k, v)) = p.split_once('=') {
                        r.insert(k.to_uppercase(), v.to_string());
                    }
                }
                e.4 = Some(r);
            }
            "EXDATE" => {
                for x in val.split(',') {
                    if let Some(c) = ics_date(params, x) {
                        e.5.insert(c.dt.date());
                    }
                }
            }
            _ => {}
        }
    }
    res
}

#[allow(dead_code)]
pub fn now_date(n: &DateTime<Local>) -> NaiveDate {
    n.date_naive()
}
