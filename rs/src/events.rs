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

/// BYDAY для місяця: «2TU» - другий вівторок, «-1FR» - остання п'ятниця, «TU» - кожен вівторок (або за BYSETPOS)
fn month_byday(byday: &str, setpos: Option<i64>, d: NaiveDate) -> bool {
    let first = d.with_day(1).unwrap_or(d);
    let len = (first + chrono::Months::new(1) - first).num_days();
    let day = d.day() as i64;
    let items: Vec<(i64, &str)> = byday.split(',').filter_map(|x| {
        let x = x.trim();
        let (n, wd) = x.split_at(x.len().checked_sub(2).filter(|i| x.is_char_boundary(*i))?);
        Some((n.trim_start_matches('+').parse().unwrap_or(0), wd))
    }).collect();
    let hit = |d: NaiveDate, day: i64| items.iter().any(|(n, wd)| *wd == dow_code(d) && (*n == 0 || *n == (day - 1) / 7 + 1 || *n == -((len - day) / 7 + 1)));
    if !hit(d, day) {
        return false;
    }
    match setpos {
        None => true,
        Some(p) => {
            let all: Vec<i64> = (1..=len).filter(|k| hit(first + Duration::days(k - 1), *k)).collect();
            let i = if p > 0 { p - 1 } else { all.len() as i64 + p };
            usize::try_from(i).ok().and_then(|i| all.get(i)) == Some(&day)
        }
    }
}

/// День місяця для MONTHLY/YEARLY: BYDAY, BYMONTHDAY або той самий день, що в першої події
fn day_in_month(start: NaiveDate, rule: &Rule, d: NaiveDate) -> bool {
    let monthday = rule.get("BYMONTHDAY").map(|b| {
        let len = (d.with_day(1).unwrap_or(d) + chrono::Months::new(1) - d.with_day(1).unwrap_or(d)).num_days();
        b.split(',').filter_map(|x| x.trim().parse::<i64>().ok()).any(|n| n == d.day() as i64 || (n < 0 && len + 1 + n == d.day() as i64))
    });
    let byday = rule.get("BYDAY").map(|b| month_byday(b, rule.get("BYSETPOS").and_then(|p| p.parse().ok()), d));
    match (byday, monthday) {
        (None, None) => d.day() == start.day(),
        (a, b) => a.unwrap_or(true) && b.unwrap_or(true),
    }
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
        Some("MONTHLY") => (((d.year() - start.year()) * 12 + d.month() as i32 - start.month() as i32) as i64) % int == 0 && day_in_month(start, rule, d),
        Some("YEARLY") => {
            let mon = rule.get("BYMONTH").map_or(d.month() == start.month(), |b| b.split(',').any(|m| m.trim().parse() == Ok(d.month())));
            ((d.year() - start.year()) as i64) % int == 0 && mon && day_in_month(start, rule, d)
        }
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
            // «31 числа», «5-й вівторок» і списки днів бувають не щомісяця: їх рахуємо поштучно нижче
            Some("MONTHLY") if start.day() <= 28 && !rule.contains_key("BYDAY") && !rule.contains_key("BYMONTHDAY") => return (((d.year() - start.year()) * 12 + d.month() as i32 - start.month() as i32) as i64) / int + 1 <= cnt,
            Some("YEARLY") if start.day() <= 28 && !rule.contains_key("BYDAY") && !rule.contains_key("BYMONTHDAY") && !rule.contains_key("BYMONTH") => return (d.year() - start.year()) as i64 / int + 1 <= cnt,
            _ => {}
        }
        let (mut n, mut x) = (0, start);
        for _ in 0..40000 {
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

#[derive(Default)]
struct VEv {
    start: Option<IcsDt>,
    end: Option<IcsDt>,
    summary: String,
    status: String,
    rule: Option<Rule>,
    ex: HashSet<NaiveDate>,
    uid: String,
    rec_id: Option<NaiveDate>, // це змінений екземпляр серії: дата, на яку він припадав спочатку
}

pub fn ics_events(text: &str, from: NaiveDate, days: i64) -> Vec<Ev> {
    let evs = parse_ics(text);
    // перенесені й скасовані екземпляри: на початковій даті серія їх не показує (сам перенесений іде окремою подією)
    let moved: HashSet<(&str, NaiveDate)> = evs.iter().filter_map(|e| Some((e.uid.as_str(), e.rec_id?))).collect();
    let mut res = Vec::new();
    for e in &evs {
        let Some(st) = e.start else { continue };
        if e.summary.is_empty() || e.status == "CANCELLED" {
            continue;
        }
        let day0 = st.dt.date();
        for i in 0..days {
            let d = from + Duration::days(i);
            let hit = if let Some(r) = &e.rule {
                rule_day(day0, r, d) && !e.ex.contains(&d) && !moved.contains(&(e.uid.as_str(), d))
            } else if st.all_day {
                let end_d = match e.end {
                    // деякі календарі пишуть DTEND того самого дня: подія все одно триває щонайменше день
                    Some(e) if e.all_day => e.dt.date().max(day0 + Duration::days(1)),
                    _ => day0 + Duration::days(1),
                };
                d >= day0 && d < end_d
            } else {
                d == day0
            };
            if hit {
                res.push(Ev { date: d, time: if st.all_day { None } else { Some(st.dt.time()) }, text: e.summary.clone() });
            }
        }
    }
    res
}

fn parse_ics(text: &str) -> Vec<VEv> {
    let unfolded = text.replace("\r\n ", "").replace("\r\n\t", "").replace("\n ", "").replace("\n\t", "");
    let mut res = Vec::new();
    let mut ev: Option<VEv> = None;
    let mut in_alarm = false;
    for line in unfolded.lines() {
        let line = line.trim_end_matches('\r');
        match line {
            "BEGIN:VEVENT" => {
                ev = Some(VEv::default());
                in_alarm = false;
                continue;
            }
            "END:VEVENT" => {
                res.extend(ev.take());
                in_alarm = false;
                continue;
            }
            "BEGIN:VALARM" => in_alarm = true,
            "END:VALARM" => {
                in_alarm = false;
                continue;
            }
            _ => {}
        }
        let Some(e) = ev.as_mut().filter(|_| !in_alarm) else { continue };
        let Some(colon) = line.find(':') else { continue };
        let (head, val) = (&line[..colon], &line[colon + 1..]);
        let (name, params) = match head.find(';') {
            Some(p) => (&head[..p], &head[p..]),
            None => (head, ""),
        };
        match name.to_uppercase().as_str() {
            "DTSTART" => e.start = ics_date(params, val),
            "DTEND" => e.end = ics_date(params, val),
            "UID" => e.uid = val.trim().to_string(),
            "RECURRENCE-ID" => e.rec_id = ics_date(params, val).map(|c| c.dt.date()),
            "SUMMARY" => e.summary = val.replace("\\n", " ").replace("\\N", " ").replace("\\,", ",").replace("\\;", ";").replace("\\\\", "\\").trim().to_string(),
            "STATUS" => e.status = val.trim().to_string(),
            "RRULE" => e.rule = Some(val.split(';').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.to_uppercase(), v.to_string())).collect()),
            "EXDATE" => e.ex.extend(val.split(',').filter_map(|x| ics_date(params, x)).map(|c| c.dt.date())),
            _ => {}
        }
    }
    res
}

#[allow(dead_code)]
pub fn now_date(n: &DateTime<Local>) -> NaiveDate {
    n.date_naive()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dates(body: &str, from: &str, days: i64) -> Vec<String> {
        let f = NaiveDate::parse_from_str(from, "%Y-%m-%d").unwrap();
        let mut v: Vec<String> = ics_events(body, f, days).iter().map(|e| format!("{}{}", e.date.format("%m-%d"), e.time.map(|t| t.format(" %H:%M").to_string()).unwrap_or_default())).collect();
        v.sort();
        v
    }
    fn series(start: &str, rule: &str) -> String {
        format!("BEGIN:VEVENT\r\nUID:a\r\nDTSTART;VALUE=DATE:{start}\r\nRRULE:{rule}\r\nSUMMARY:x\r\nEND:VEVENT\r\n")
    }

    #[test]
    fn monthly_rules() {
        // 13.01.2026 - другий вівторок
        assert_eq!(dates(&series("20260113", "FREQ=MONTHLY;BYDAY=2TU"), "2026-01-01", 120), ["01-13", "02-10", "03-10", "04-14"]);
        assert_eq!(dates(&series("20260130", "FREQ=MONTHLY;BYDAY=-1FR"), "2026-01-01", 90), ["01-30", "02-27", "03-27"]);
        assert_eq!(dates(&series("20260113", "FREQ=MONTHLY;BYDAY=TU;BYSETPOS=2"), "2026-01-01", 60), ["01-13", "02-10"]);
        assert_eq!(dates(&series("20260113", "FREQ=MONTHLY;BYDAY=2TU;COUNT=2"), "2026-01-01", 120), ["01-13", "02-10"]);
        assert_eq!(dates(&series("20260115", "FREQ=MONTHLY"), "2026-01-01", 60), ["01-15", "02-15"]);
        assert_eq!(dates(&series("20260131", "FREQ=MONTHLY;BYMONTHDAY=-1"), "2026-01-01", 60), ["01-31", "02-28"]);
        assert_eq!(dates(&series("20260131", "FREQ=MONTHLY;COUNT=2"), "2026-01-01", 200), ["01-31", "03-31"]);
        assert_eq!(dates(&series("20250115", "FREQ=YEARLY"), "2026-01-01", 60), ["01-15"]);
    }

    #[test]
    fn all_day_span() {
        let e = |end: &str| format!("BEGIN:VEVENT\r\nDTSTART;VALUE=DATE:20260110\r\nDTEND;VALUE=DATE:{end}\r\nSUMMARY:x\r\nEND:VEVENT\r\n");
        assert_eq!(dates(&e("20260112"), "2026-01-01", 28), ["01-10", "01-11"]);
        assert_eq!(dates(&e("20260110"), "2026-01-01", 28), ["01-10"]);
    }

    #[test]
    fn moved_and_cancelled_instances() {
        let s = "BEGIN:VEVENT\r\nUID:a\r\nDTSTART;TZID=Europe/Kiev:20260105T100000\r\nRRULE:FREQ=WEEKLY;BYDAY=MO\r\nSUMMARY:x\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:a\r\nRECURRENCE-ID;TZID=Europe/Kiev:20260112T100000\r\nDTSTART;TZID=Europe/Kiev:20260114T120000\r\nSUMMARY:x\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:a\r\nRECURRENCE-ID;TZID=Europe/Kiev:20260119T100000\r\nDTSTART;TZID=Europe/Kiev:20260119T100000\r\nSTATUS:CANCELLED\r\nSUMMARY:x\r\nEND:VEVENT\r\n";
        assert_eq!(dates(s, "2026-01-01", 28), ["01-05 10:00", "01-14 12:00", "01-26 10:00"]);
    }
}
