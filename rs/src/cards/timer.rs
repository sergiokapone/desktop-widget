// Таймер: пресети 5/15/25, +5, пуск/пауза, скинути, колесо миші ±1 хв. Місце під смужку зарезервоване (висота картки стала).
use crate::card::*;
use crate::gfx::*;
use chrono::Timelike;
use std::time::{Duration, Instant};

pub struct Timer {
    rem: u64,
    end: Option<Instant>,
    total: u64,
    preset: u32,
    alarm: Option<Instant>,
}

impl Timer {
    pub fn new() -> Timer {
        Timer { rem: 0, end: None, total: 1500, preset: 25, alarm: None }
    }
    fn running(&self) -> bool {
        self.end.is_some()
    }
    fn remaining(&self) -> u64 {
        match self.end {
            Some(e) => e.saturating_duration_since(Instant::now()).as_secs_f64().ceil() as u64,
            None => self.rem,
        }
    }
    fn start(&mut self, min: u32) {
        self.preset = min;
        self.total = min as u64 * 60;
        self.rem = self.total;
        self.end = Some(Instant::now() + Duration::from_secs(self.total));
        self.silence();
    }
    /// скасовує тривогу й обриває звук, що ще грає
    fn silence(&mut self) {
        if self.alarm.take().is_some() {
            crate::alarm::stop();
        }
    }
    fn reset(&mut self) {
        self.end = None;
        self.rem = 0;
        self.silence();
    }
    fn toggle(&mut self) {
        if self.alarm.is_some() {
            self.reset();
        } else if self.running() {
            self.rem = self.remaining().max(1);
            self.end = None;
        } else if self.rem == 0 {
            self.start(self.preset);
        } else {
            self.end = Some(Instant::now() + Duration::from_secs(self.rem));
        }
    }
    fn add(&mut self, delta: i64) {
        self.silence();
        let cur = self.remaining() as i64;
        if cur == 0 && delta > 0 {
            self.start(((delta as f64 / 60.0).round() as u32).max(1));
            return;
        }
        let nxt = (cur + delta).clamp(0, 36000);
        if nxt == 0 {
            self.reset();
            return;
        }
        if nxt as u64 > self.total {
            self.total = nxt as u64;
        }
        self.rem = nxt as u64;
        if self.running() {
            self.end = Some(Instant::now() + Duration::from_secs(nxt as u64));
        }
    }
}

impl Card for Timer {
    fn key(&self) -> String {
        "timer".into()
    }
    fn title(&self) -> Option<String> {
        Some("Таймер".into())
    }
    fn warn(&self) -> u8 {
        if self.alarm.is_some() {
            2
        } else if self.running() && self.remaining() <= 30 {
            1
        } else {
            0
        }
    }
    fn hold(&self) -> bool {
        self.running() || self.rem > 0 || self.alarm.is_some()
    }
    fn tick(&mut self, env: &mut Env) {
        if let Some(e) = self.end {
            if Instant::now() >= e {
                self.end = None;
                self.rem = 0;
                self.alarm = Some(Instant::now());
                let (mode, voice, say) = (env.cfg.s("timerSound", "beep"), env.cfg.s("timerVoice", ""), env.cfg.s("timerSay", "Час вийшов"));
                crate::alarm::play(&mode, &voice, &say, env.cfg.i("timerSeconds", 8).clamp(2, 30) as u32, &env.root.join("sounds\\timer.wav"));
                env.log(&format!("timer done ({}m)", self.preset));
                env.toast.push(("Таймер завершено".into(), format!("{} хв вийшли", self.preset)));
            }
        } else if let Some(a) = self.alarm {
            if a.elapsed() >= Duration::from_secs(60) {
                self.alarm = None;
            }
        }
    }
    fn click(&mut self, id: i32, _env: &mut Env) {
        match id {
            5 | 15 | 25 => self.start(id as u32),
            100 => self.add(300),
            101 => self.toggle(),
            102 => self.reset(),
            _ => {}
        }
    }
    fn wheel(&mut self, delta: i32, _env: &mut Env) {
        self.add(if delta > 0 { 60 } else { -60 });
    }
    fn content(&mut self, cv: &mut Cv, w: f32, env: &Env) -> f32 {
        let sec = self.remaining();
        let idle = !self.running() && sec == 0 && self.alarm.is_none();
        let (txt, sub, col, frac);
        if idle {
            txt = format!("{:02}:00", self.preset);
            sub = "Готовий".to_string();
            col = "#8A97A6";
            frac = None;
        } else {
            let (m, s) = (sec / 60, sec % 60);
            txt = if m >= 60 { format!("{}:{:02}:{:02}", m / 60, m % 60, s) } else { format!("{:02}:{:02}", m, s) };
            frac = Some((sec as f64 / self.total.max(1) as f64).clamp(0.0, 1.0) as f32);
            if self.alarm.is_some() {
                sub = "Час вийшов!".to_string();
                col = "#FF5A4D";
            } else if self.running() {
                let e = (sod(&env.now) as u64 + sec) % 86400;
                sub = format!("до {:02}:{:02}", e / 3600, e / 60 % 60);
                col = if sec <= 60 { "#FFB547" } else { "#47A8FF" };
            } else {
                sub = "На паузі".to_string();
                col = "#FFB547";
            }
        }
        let disp = T::new(24.0).light().c(col).center();
        let subt = T::new(9.0).c("#8FA3B5").op(0.85).center();
        let pill = T::new(9.5).semi();
        let icon = T::new(14.0).mdl();
        // вертикальна розкладка (як StackPanel у WPF)
        let y_disp = -2.0;
        let disp_h = cv.line_h(&disp);
        let sub_h = cv.line_h(&subt);
        let y_sub = y_disp + disp_h;
        let y_bar = y_sub + sub_h + 4.0;
        let y_pill = y_bar + 3.0 + 4.0 + 3.0;
        let pill_h = cv.line_h(&pill) + 4.0;
        let y_btn = y_pill + pill_h + 2.0;
        let btn_h = cv.line_h(&icon) + 6.0;
        let total = y_btn + btn_h;
        if cv.dry {
            return total;
        }
        cv.text(&disp, &txt, 0.0, y_disp, w);
        cv.text(&subt, &sub, 0.0, y_sub, w);
        if let Some(f) = frac {
            cv.rect(0.0, y_bar, w, 3.0, 1.5, hex("#33FFFFFF"));
            let fw = (w * f).max(3.0).min(w);
            let c = if self.alarm.is_some() { "#FF5A4D" } else { col };
            cv.rect(0.0, y_bar, fw, 3.0, 1.5, hex(c));
        }
        // пігулки: Border з Margin 2 по боках, Padding 5,2
        let pills = [("5", 5), ("15", 15), ("25", 25), ("+5", 100)];
        let widths: Vec<f32> = pills.iter().map(|(t, _)| cv.width(&pill, t) + 10.0).collect();
        let total_w: f32 = widths.iter().map(|x| x + 4.0).sum();
        let mut x = (w - total_w) / 2.0 + 2.0;
        for (i, (t, id)) in pills.iter().enumerate() {
            let hov = cv.hov(*id);
            cv.rect(x, y_pill, widths[i], pill_h, 4.0, hex(if hov { "#35FFFFFF" } else { "#18FFFFFF" }));
            cv.text(&pill.clone().c(if hov { "#FFFFFF" } else { "#D5DEE7" }), t, x + 5.0, y_pill + 2.0, widths[i]);
            cv.hit(x - 2.0, y_pill, widths[i] + 4.0, pill_h, *id);
            x += widths[i] + 4.0;
        }
        // кнопки з іконок Segoe MDL2: ширина = гліф + padding 7+7
        let glyphs = [(if self.running() { "\u{E769}" } else { "\u{E768}" }, 14.0, 101), ("\u{E72C}", 13.0, 102)];
        let bw: Vec<f32> = glyphs.iter().map(|(g, s, _)| cv.width(&T::new(*s).mdl(), g) + 14.0).collect();
        let mut x = (w - bw.iter().sum::<f32>()) / 2.0;
        for (i, (g, s, id)) in glyphs.iter().enumerate() {
            let hov = cv.hov(*id);
            if hov {
                cv.rect(x, y_btn, bw[i], btn_h, 0.0, hex("#22FFFFFF"));
            }
            let t = T::new(*s).mdl().c(if hov { "#FFFFFF" } else { "#D5DEE7" });
            let th = cv.line_h(&t);
            cv.text(&t, g, x + 7.0, y_btn + (btn_h - th) / 2.0, bw[i]);
            cv.hit(x, y_btn, bw[i], btn_h, *id);
            x += bw[i];
        }
        let _ = env.now.hour();
        total
    }
}
