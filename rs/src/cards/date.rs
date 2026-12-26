// Картка дати: біла шапка з днем тижня, синій градієнт із числом, місяцем і списком подій (events.txt + iCal).
use crate::agenda::day_label;
use crate::card::*;
use crate::gfx::*;
use chrono::Datelike;

pub struct DateCard;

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
    fn content(&mut self, cv: &mut Cv, w: f32, env: &Env) -> f32 {
        let m = env.cfg.i("eventsMax", 0);
        draw(cv, w, env, Some(if m > 0 { m as usize } else if env.horiz { 3 } else { 4 }))
    }
}

/// Сама картка; max - скільки подій показувати, None - скільки влізе в cv.fill_h (подробиці календаря)
pub fn draw(cv: &mut Cv, w: f32, env: &Env, max: Option<usize>) -> f32 {
    let now = env.now;
    let tn = T::new(13.0).semi().c("#C0392B").center();
    let top_h = cv.line_h(&tn) + 8.0;
    let num_t = T::new(50.0).light().center();
    let my_t = T::new(11.0).center();
    let ev_t = T::new(10.0);
    // висота списку подій
    let ev_lh = cv.line_h(&ev_t);
    let mut ev_h = 0.0;
    let list = env.agenda.upcoming(&now);
    let num_h = cv.line_h(&num_t) - 6.0;
    let max = max.unwrap_or_else(|| {
        let room = cv.fill_h - top_h - num_h - cv.line_h(&my_t) - 14.0;
        let n = (room / ev_lh).floor().max(0.0) as usize;
        if list.len() <= n { n } else { ((room - cv.line_h(&T::new(9.0))) / ev_lh).floor().max(0.0) as usize } // з рядком «ще N»
    });
    if list.is_empty() {
        ev_h += cv.line_h(&T::new(10.0));
    } else {
        ev_h += ev_lh * list.len().min(max) as f32;
        if list.len() > max {
            ev_h += cv.line_h(&T::new(9.0));
        }
    }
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
    if list.is_empty() {
        cv.text(&T::new(10.0).c("#CFE6FF").op(0.7).center(), "Подій немає", ex, y, ew);
    } else {
        let lbl = T::new(10.0).semi().c("#BFE0FF");
        for e in list.iter().take(max) {
            let l = day_label(e, &now);
            let head = if l.is_empty() { "• ".to_string() } else { format!("{l} ") };
            let hw = cv.width(&lbl, &head);
            cv.text(&lbl, &head, ex, y, ew);
            cv.text(&ev_t.clone().trim(), &e.text, ex + hw, y, ew - hw);
            y += ev_lh;
        }
        if list.len() > max {
            cv.text(&T::new(9.0).c("#BFE0FF").op(0.7).right(), &format!("ще {}", list.len() - max), ex, y, ew);
        }
    }
    total
}
