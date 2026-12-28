//! Накладки поверх карток: довідка, панель, кнопки дій, скасування.

use super::*;

impl App {
    /// Власна палітра, якщо в theme не auto/dark/light
    pub(crate) fn palette(&self) -> Option<Pal> {
        let name = self.env.cfg.s("theme", "auto").to_lowercase();
        if name != "custom" {
            return Pal::preset(&name);
        }
        let mut p = Pal::preset("amber")?;
        for (key, c) in [("bg", &mut p.bg), ("text", &mut p.text), ("accent", &mut p.accent)] {
            if let Some(s) = self.env.cfg.get("themeColors").and_then(|v| v.get(key)).and_then(|v| v.as_str()) {
                *c = hex(s);
                c[3] = 255;
            }
        }
        Some(p)
    }

    /// true - накладки беруть кольори світлої теми; для власної палітри вони беруть темні й перефарбовуються
    pub(crate) fn light(&self) -> bool {
        if self.palette().is_some() {
            return false;
        }
        match self.env.cfg.s("theme", "auto").to_lowercase().as_str() {
            "light" => true,
            "dark" => false,
            _ => self.sys_light,
        }
    }

    /// Чи можна зараз показувати накладки над карткою під курсором
    pub(crate) fn overlay_ok(&self) -> bool {
        !self.edit && !self.bar_open && self.cdrag.is_none() && self.drag.is_none() && self.slider_drag.is_none()
    }

    /// Куди поставити «?»: кут картки, який не зайнятий значками дій і де вміст найменше відрізняється від чистого тла.
    /// Викликати одразу після малювання карток, до накладок; вибір тримається, поки курсор на картці
    pub(crate) fn pick_help(&mut self) {
        let Some((idx, _)) = self.card_hover.filter(|_| self.env.cfg.b("cardHelp", true)) else {
            self.help_at = None;
            return;
        };
        if self.help_at.map_or(false, |h| h.0 == idx) {
            return;
        }
        self.help_at = None;
        let Some(p) = self.placed.iter().find(|p| p.idx == idx) else { return };
        let key = self.cards[idx].key();
        if tips::for_card(&key, &self.env).is_none() {
            return;
        }
        let act = !actions::for_card(&key, &self.env).is_empty();
        let hide = self.env.cfg.b("cardActions", true);
        let (ab, hb) = (actions::bottom_anchor(&key), actions::hide_bottom(&key));
        let (d, m) = (HELP_D, 5.0);
        let (l, r, t, b) = (p.x + m, p.x + p.w - m - d, p.y + m, p.y + p.h - m - d);
        // (праворуч, унизу, зайнято): ліворуч унизу, праворуч унизу, ліворуч угорі, праворуч угорі (там ще й панель кнопок віджета)
        let all = [(false, true, false), (true, true, (act && ab) || (hide && hb)), (false, false, hide && !hb), (true, false, (act && !ab) || p.y < 30.0)];
        let (s, wpx) = (self.cv.s, self.cv.pm.width() as usize);
        let (cur, base) = (self.cv.pm.data(), &self.base);
        let mut best: Option<(usize, bool, bool)> = None;
        for (right, low, _) in all.iter().filter(|c| !c.2) {
            let (x, y) = (if *right { r } else { l }, if *low { b } else { t });
            let (x0, x1) = ((x * s).max(0.0) as usize, (((x + d) * s) as usize).min(wpx));
            let mut diff = 0;
            for row in (y * s).max(0.0) as usize..((y + d) * s) as usize {
                let (a, b) = ((row * wpx + x0) * 4, (row * wpx + x1) * 4);
                if a < b && b <= cur.len() && b <= base.len() {
                    diff += cur[a..b].chunks_exact(4).zip(base[a..b].chunks_exact(4)).filter(|(p, q)| p != q).count();
                }
            }
            if best.map_or(true, |b| diff < b.0) {
                best = Some((diff, *right, *low));
            }
        }
        self.help_at = best.map(|(_, right, low)| (idx, right, low));
    }

    /// Значок «?» у вільному куті картки; сама довідка відкривається в панелі, поки курсор на ньому
    pub(crate) fn draw_help(&mut self, light: bool) {
        let (Some((idx, t0)), Some((h, right, low))) = (self.card_hover, self.help_at) else { return };
        let Some(p) = self.placed.iter().find(|p| p.idx == idx) else { return };
        let (x, y) = (if right { p.x + p.w - 5.0 - HELP_D } else { p.x + 5.0 }, if low { p.y + p.h - 5.0 - HELP_D } else { p.y + 5.0 });
        let a = ((t0.elapsed().as_millis() as f32 - self.env.cfg.i("actionDelayMs", 350) as f32) / 150.0).clamp(0.0, 1.0);
        if h != idx || a <= 0.0 || !self.overlay_ok() {
            return;
        }
        let peek_new = self.peek.as_ref().map_or(false, |p| p.born.elapsed().as_millis() < 300);
        self.cv.ox = 0.0;
        self.cv.oy = 0.0;
        self.cv.card = idx;
        self.cv.chrome_colors();
        let hov = self.cv.hov(HELP_HIT);
        let fade = |c: &str| -> Col {
            let mut c = hex(c);
            c[3] = (c[3] as f32 * a * if hov { 1.0 } else { 0.7 }).round() as u8;
            c
        };
        let (bg, fg, ring) = if light { ("#F2FFFFFF", if hov { "#0F1A24" } else { "#5B6B7B" }, "#40000000") } else { ("#E6101923", if hov { "#FFFFFF" } else { "#B8C7D6" }, "#50FFFFFF") };
        let r = HELP_D / 2.0;
        self.cv.circle(x + r, y + r, r, fade(bg));
        self.cv.circle_line(x + r, y + r, r - 0.5, fade(ring), 1.0);
        let t = T::new(10.0).semi().rgb(fade(fg)).center();
        let th = self.cv.line_h(&t);
        self.cv.text(&t, "?", x, y + (HELP_D - th) / 2.0, HELP_D);
        if a >= 0.6 && !peek_new {
            self.cv.hit(x - 2.0, y - 2.0, HELP_D + 4.0, HELP_D + 4.0, HELP_HIT);
        }
        self.cv.card = 0;
    }

    /// Панель поверх віджета поруч із карткою: подробиці (розклад світла, графіки курсів, погода по годинах),
    /// а поки курсор на «?» - довідка. Зникає, щойно курсор залишає картку
    pub(crate) fn draw_panel(&mut self, light: bool) {
        self.panel_rc = None;
        let Some((idx, t0)) = self.card_hover else { return };
        if !self.overlay_ok() || self.undo.is_some() {
            return;
        }
        let help = self.hover == Some((idx, HELP_HIT));
        let a = if help { 1.0 } else { ((t0.elapsed().as_millis() as f32 - self.env.cfg.i("detailsDelayMs", 600) as f32) / 150.0).clamp(0.0, 1.0) };
        if a <= 0.0 || (!help && !self.env.cfg.b("cardDetails", true)) {
            return;
        }
        let Some(card) = self.placed.iter().find(|p| p.idx == idx).map(|p| (p.x, p.y, p.w, p.h)) else { return };
        let (lw, lh) = (self.wpx as f32 / self.cv.s, self.hpx as f32 / self.cv.s);
        let twin = !help && self.cards[idx].details_twin();
        let pad = if twin { 0.0f32 } else { 10.0 };
        let tt = T::new(10.0).wrap().c("#DDE7F0");
        let txt = if help { tips::for_card(&self.cards[idx].key(), &self.env) } else { None };
        let maxw = (lw - 6.0).min(if help { 250.0 } else if self.env.horiz { 480.0 } else { 304.0 });
        let (iw, ih) = match &txt {
            Some(t) => self.cv.measure(&tt, t, maxw - 2.0 * pad),
            None if twin => (card.2, card.3 + 2.0),
            None => {
                self.cv.dry = true;
                let h = self.cards[idx].details(&mut self.cv, maxw - 2.0 * pad, &self.env);
                self.cv.dry = false;
                (maxw - 2.0 * pad, h)
            }
        };
        if ih <= 0.0 {
            return;
        }
        let (bw, bh) = (iw + 2.0 * pad, ih + 2.0 * pad - 2.0);
        let (x, y) = if twin { panel::twin(card, (lw, lh)) } else { panel::place(card, (bw, bh), (lw, lh)) };
        // поява: змішуємо готову панель із тим, що було під нею
        let under = if a < 1.0 { Some(self.cv.pm.data().to_vec()) } else { None };
        self.cv.ox = 0.0;
        self.cv.oy = 0.0;
        self.cv.card = usize::MAX;
        self.cv.chrome_colors();
        self.panel_rc = Some((x, y, bw, bh));
        // рамка картки, до якої належить панель
        self.cv.rect_line(card.0, card.1, card.2, card.3, 10.0, hex(if light { "#991767C2" } else { "#8C7CC4FF" }), 1.5);
        if !twin {
            self.cv.rect(x, y, bw, bh, 9.0, hex(if light { "#FAFFFFFF" } else { "#F7101923" }));
            self.cv.rect_line(x, y, bw, bh, 9.0, hex(if light { "#38000000" } else { "#48FFFFFF" }), 1.0);
        }
        self.cv.recolor = (light || self.cv.pal.is_some()) && !twin; // картка дати має власні кольори в усіх темах
        self.cv.ox = x + pad;
        self.cv.oy = if twin { y } else { y + pad - 2.0 };
        match &txt {
            Some(t) => {
                self.cv.text(&tt, t, 0.0, 0.0, iw + 0.5);
            }
            None => {
                self.cv.fill_h = if twin { bh } else { 0.0 };
                self.cards[idx].details(&mut self.cv, iw, &self.env);
                self.cv.fill_h = 0.0;
            }
        }
        if let Some(u) = under {
            for (d, s) in self.cv.pm.data_mut().iter_mut().zip(u) {
                if *d != s {
                    *d = (s as f32 + (*d as f32 - s as f32) * a).round() as u8;
                }
            }
        }
        self.cv.chrome_colors();
        self.cv.ox = 0.0;
        self.cv.oy = 0.0;
        self.cv.card = 0;
    }

    /// Значки дій у куті картки під курсором: з'являються із затримкою, плавно; нічого не зсувають
    pub(crate) fn draw_actions(&mut self, light: bool) {
        let Some((idx, t0)) = self.card_hover else { return };
        if !self.env.cfg.b("cardActions", true) || self.edit || self.bar_open || self.cdrag.is_some() || self.drag.is_some() {
            return;
        }
        let delay = self.env.cfg.i("actionDelayMs", 350) as f32;
        let a = ((t0.elapsed().as_millis() as f32 - delay) / 150.0).clamp(0.0, 1.0);
        if a <= 0.0 {
            return;
        }
        let Some(p) = self.placed.iter().find(|p| p.idx == idx) else { return };
        let (px, py, pw, ph) = (p.x, p.y, p.w, p.h);
        let key = self.cards[idx].key();
        let acts = actions::for_card(&key, &self.env);
        let can_hide = (0..self.cards.len()).filter(|i| self.visible(*i)).count() > 1;
        if acts.is_empty() && !can_hide {
            return;
        }
        let sc = self.cv.s;
        let lw = self.wpx as f32 / sc;
        let bottom = actions::bottom_anchor(&key);
        self.cv.ox = 0.0;
        self.cv.oy = 0.0;
        self.cv.card = idx;
        self.cv.chrome_colors();
        let peek_new = self.peek.as_ref().map_or(false, |p| p.born.elapsed().as_millis() < 300);
        let (d, r) = (18.0f32, 9.0f32);
        let y = if bottom { py + ph - 5.0 - d } else { py + 5.0 };
        let fade = |c: Col, k: f32| -> Col {
            let mut c = c;
            c[3] = (c[3] as f32 * k * a).round() as u8;
            c
        };
        for (k, ac) in acts.iter().enumerate() {
            let x = px + pw - 5.0 - d - k as f32 * (d + 3.0);
            let id = 9000 + k as i32;
            let hov = self.cv.hov(id);
            let (bg, fg, ring) = match (light, hov) {
                (false, false) => ("#B0101923", "#B8C7D6", "#30FFFFFF"),
                (false, true) => ("#E6101923", "#FFFFFF", "#60FFFFFF"),
                (true, false) => ("#CCFFFFFF", "#5B6B7B", "#26000000"),
                (true, true) => ("#F2FFFFFF", "#0F1A24", "#50000000"),
            };
            let k_op: f32 = if hov { 1.0 } else { 0.55 };
            self.cv.circle(x + r, y + r, r, fade(hex(bg), k_op.max(0.55)));
            self.cv.circle_line(x + r, y + r, r - 0.5, fade(hex(ring), k_op), 1.0);
            let t = T::new(10.5).mdl().rgb(fade(hex(fg), 1.0)).center();
            let th = self.cv.line_h(&t);
            self.cv.text(&t, ac.glyph, x, y + (d - th) / 2.0, d);
            if a >= 0.6 && !peek_new {
                self.cv.hit(x - 2.0, y - 2.0, d + 4.0, d + 4.0, id);
            }
            if hov {
                let tt = T::new(10.0).c(if light { "#1B2733" } else { "#DDE7F0" });
                let tw = self.cv.width(&tt, &ac.tip) + 14.0;
                let tx = (x + r - tw / 2.0).clamp(2.0, (lw - tw - 2.0).max(2.0));
                let ty = if bottom { y - 24.0 } else { y + d + 5.0 };
                self.cv.rect(tx, ty, tw, 20.0, 6.0, hex(if light { "#F2FFFFFF" } else { "#F0101923" }));
                self.cv.rect_line(tx, ty, tw, 20.0, 6.0, hex(if light { "#30000000" } else { "#40FFFFFF" }), 1.0);
                self.cv.text(&tt, &ac.tip, tx + 7.0, ty + (20.0 - self.cv.line_h(&tt)) / 2.0, tw);
            }
        }
        // «×»: сховати картку (повернути можна кнопкою «Скасувати» або в меню); у лівому верхньому куті, а де там стрілка - унизу праворуч
        if can_hide {
            let hd = 16.0f32;
            let low = actions::hide_bottom(&key);
            let (hx, hy) = if low { (px + pw - 5.0 - hd - acts.len() as f32 * (d + 3.0), py + ph - 6.0 - hd) } else { (px + 5.0, py + 5.0) };
            let hov = self.cv.hov(9100);
            if hov || low {
                self.cv.circle(hx + hd / 2.0, hy + hd / 2.0, hd / 2.0, fade(hex(if light { "#F2FFFFFF" } else { "#E6101923" }), 1.0));
            }
            let col = match (light, hov) {
                (false, false) => "#8CB8C7D6",
                (false, true) => "#FF6B6B",
                (true, false) => "#8C5B6B7B",
                (true, true) => "#C62828",
            };
            let t = T::new(9.5).mdl().rgb(fade(hex(col), 1.0)).center();
            let th = self.cv.line_h(&t);
            self.cv.text(&t, "\u{E711}", hx, hy + (hd - th) / 2.0, hd);
            if a >= 0.6 && !peek_new {
                self.cv.hit(hx - 2.0, hy - 2.0, hd + 4.0, hd + 4.0, 9100);
            }
            if hov {
                let tt = T::new(10.0).c(if light { "#1B2733" } else { "#DDE7F0" });
                let tip = "Сховати картку";
                let tw = self.cv.width(&tt, tip) + 14.0;
                let tx = hx.clamp(2.0, (lw - tw - 2.0).max(2.0));
                let ty = if low { hy - 25.0 } else { hy + hd + 5.0 };
                self.cv.rect(tx, ty, tw, 20.0, 6.0, hex(if light { "#F2FFFFFF" } else { "#F0101923" }));
                self.cv.rect_line(tx, ty, tw, 20.0, 6.0, hex(if light { "#30000000" } else { "#40FFFFFF" }), 1.0);
                self.cv.text(&tt, tip, tx + 7.0, ty + (20.0 - self.cv.line_h(&tt)) / 2.0, tw);
            }
        }
        self.cv.card = 0;
    }

    /// Плашка «Сховано: … · Скасувати» знизу по центру на 6 секунд
    pub(crate) fn draw_undo(&mut self, light: bool) {
        let Some((_, name, t0)) = self.undo.clone() else { return };
        if t0.elapsed().as_secs() >= 6 {
            return;
        }
        let sc = self.cv.s;
        let (lw, lh) = (self.wpx as f32 / sc, self.hpx as f32 / sc);
        let tt = T::new(10.5).c(if light { "#1B2733" } else { "#DDE7F0" });
        let bt = T::new(10.5).semi().c(if light { "#1767C2" } else { "#7CC4FF" });
        let label = format!("Сховано: {name}");
        let (lwid, bwid) = (self.cv.width(&tt, &label), self.cv.width(&bt, "Скасувати"));
        let pw = lwid + bwid + 38.0;
        let (px, py) = (((lw - pw) / 2.0).max(2.0), (lh - 34.0).max(2.0));
        self.cv.ox = 0.0;
        self.cv.oy = 0.0;
        self.cv.card = usize::MAX;
        self.cv.chrome_colors();
        self.cv.rect(px, py, pw, 26.0, 13.0, hex(if light { "#F5FFFFFF" } else { "#F0101923" }));
        self.cv.rect_line(px, py, pw, 26.0, 13.0, hex(if light { "#30000000" } else { "#40FFFFFF" }), 1.0);
        self.cv.text(&tt, &label, px + 14.0, py + (26.0 - self.cv.line_h(&tt)) / 2.0, lwid + 2.0);
        let bx = px + 14.0 + lwid + 10.0;
        let hov = self.cv.hov(9101);
        if hov {
            self.cv.rect(bx - 5.0, py + 3.0, bwid + 10.0, 20.0, 10.0, hex(if light { "#1A000000" } else { "#22FFFFFF" }));
        }
        self.cv.text(&bt, "Скасувати", bx, py + (26.0 - self.cv.line_h(&bt)) / 2.0, bwid + 2.0);
        self.cv.hit(bx - 5.0, py + 3.0, bwid + 10.0, 20.0, 9101);
        self.cv.card = 0;
    }
}
