//! Малювання вікна та вивід на екран.

use super::*;

impl App {
    pub(crate) fn render(&mut self) {
        let (placed, wl, hl) = self.layout();
        // масштаб: DPI системи і підгонка під висоту екрана (кроками по 2 %, без дрібних стрибків)
        let m = &self.mons[self.main_mon];
        let avail = (m.wa.bottom - self.anchor.1) as f32 - 14.0 * self.dpi;
        let need = hl * self.dpi;
        let ideal = if need > avail && avail > 300.0 && !self.env.horiz { avail / need } else { 1.0 };
        let cand = if ideal >= 1.0 { 1.0 } else { (ideal * 50.0).floor() / 50.0 };
        if !(self.fit <= ideal + 0.0005 && (cand - self.fit) < 0.04) {
            if (self.fit - cand).abs() > 0.001 {
                self.env.log(&format!("fit {:.2} -> {:.2} (ideal {:.2}, need {:.0}, avail {:.0}, top {})", self.fit, cand, ideal, need, avail, self.anchor.1));
            }
            self.fit = cand;
        }
        let s = self.dpi * self.fit;
        let (wpx, hpx) = ((wl * s).ceil() as i32, (hl * s).ceil() as i32);
        self.ensure_surface(wpx, hpx);
        self.cv.s = s;
        self.cv.hover = self.hover;
        self.cv.pal = self.palette();
        let light = self.light();
        let pale = light || self.cv.pal.map_or(false, |p| p.is_light()); // світле тло: слабша тінь
        // cardShadow: "off" | "light" (типово) | "normal" - м'яка тінь із шарів зі зростаючим розсіюванням
        let (shadow_n, shadow_a): (i32, u8) = match self.env.cfg.s("cardShadow", "light").to_lowercase().as_str() {
            "off" | "false" | "none" => (0, 0),
            "normal" | "strong" => (7, if pale { 9 } else { 14 }),
            _ => (6, if pale { 5 } else { 8 }),
        };
        let (ml, mt, mr, mb) = if shadow_n > 0 {
            let emax = (shadow_n - 1) as f32 * 0.9;
            (emax + 1.0, (0.4 * emax - 1.5).max(0.0) + 1.0, emax + 1.0, 1.5 + 1.6 * emax + 1.0)
        } else {
            (1.0, 1.0, 1.0, 1.0)
        };
        let ga = self.env.cfg.i("glassAlpha", 200).clamp(60, 255) as u8;
        let mut key: Vec<u32> = vec![wpx as u32, hpx as u32, s.to_bits(), light as u32, self.edit as u32, shadow_n as u32, shadow_a as u32, ga as u32];
        for p in placed.iter().filter(|p| !p.ch.plain) {
            key.extend([p.x, p.y, p.w, p.h, p.ch.border].map(f32::to_bits));
            key.extend([self.cards[p.idx].warn() as u32, p.ch.bg.is_some() as u32, u32::from_le_bytes(p.ch.bg.unwrap_or([0; 4]))]);
        }
        if let Some(p) = self.cv.pal {
            key.extend([p.bg, p.text, p.accent].map(u32::from_le_bytes));
        }
        let same_base = key == self.base_key && self.base.len() == self.cv.pm.data().len();
        let part = self.part.take().filter(|&pi| same_base && self.can_partial(pi, &placed, wpx, hpx, s));
        let mut dirty_rect: Option<(i32, i32, i32, i32)> = None;
        let mut redraw: Vec<usize> = Vec::new();
        let mut redraw_content: Vec<usize> = Vec::new();
        if let Some(pi) = part {
            // частковий кадр: повертаємо чисте тло в прямокутнику картки разом з її тінню й перемальовуємо її та сусідів, чия тінь чи край
            // потрапили в цей прямокутник; усе малювання (вектори й текст) обрізається точно по пікселях цього прямокутника
            if let Some(p) = placed.iter().find(|p| p.idx == pi) {
                let x0 = (((p.x - ml) * s).floor().max(0.0)) as i32;
                let y0 = (((p.y - mt) * s).floor().max(0.0)) as i32;
                let x1 = (((p.x + p.w + mr) * s).ceil().min(wpx as f32)) as i32;
                let y1 = (((p.y + p.h + mb) * s).ceil().min(hpx as f32)) as i32;
                let stride = wpx as usize * 4;
                let data = self.cv.pm.data_mut();
                for row in y0..y1 {
                    let o = row as usize * stride;
                    let r = o + x0 as usize * 4..o + x1 as usize * 4;
                    data[r.clone()].copy_from_slice(&self.base[r]);
                }
                let (rx0, ry0, rx1, ry1) = (x0 as f32 / s, y0 as f32 / s, x1 as f32 / s, y1 as f32 / s);
                redraw = placed
                    .iter()
                    .filter(|q| q.x - ml < rx1 && q.x + q.w + mr > rx0 && q.y - mt < ry1 && q.y + q.h + mb > ry0)
                    .map(|q| q.idx)
                    .collect();
                redraw_content = placed
                    .iter()
                    .filter(|q| {
                        q.idx == pi
                            || (q.x + q.ch.border + q.ch.pad[0] < rx1
                                && q.x + q.w - q.ch.border - q.ch.pad[2] > rx0
                                && q.y + q.ch.border + q.ch.pad[1] < ry1
                                && q.y + q.h - q.ch.border - q.ch.pad[3] > ry0)
                    })
                    .map(|q| q.idx)
                    .collect();
                self.cv.hits.retain(|h| !redraw_content.contains(&h.card));
                self.cv.set_clip_px(x0, y0, x1, y1);
                dirty_rect = Some((x0, y0, x1, y1));
            }
        } else {
            self.cv.clear();
            if same_base {
                self.cv.pm.data_mut().copy_from_slice(&self.base);
            } else {
                self.draw_base(&placed, light, ga, shadow_n, shadow_a);
                self.base.clear();
                self.base.extend_from_slice(self.cv.pm.data());
                self.base_key = key;
            }
        }
        if self.ghost {
            // порожня крайня ліва колонка: ціль для скидання картки
            let hot = matches!(self.cdrag.as_ref().and_then(|c| c.drop), Some((usize::MAX, _)));
            let gw = self.env.cfg.width();
            self.cv.ox = 0.0;
            self.cv.oy = 0.0;
            self.cv.card = usize::MAX;
            self.cv.chrome_colors();
            self.cv.rect(0.0, 0.0, gw, hl, 10.0, hex(if hot { "#3347A8FF" } else { "#1247A8FF" }));
            self.cv.rect_line(0.0, 0.0, gw, hl, 10.0, hex(if hot { "#9AD0FF" } else { "#6647A8FF" }), if hot { 2.0 } else { 1.0 });
            let gt = T::new(10.5).semi().c("#9AD0FF").center().wrap();
            let (_, th) = self.cv.measure(&gt, "Нова колонка: перетягніть картку сюди", gw - 24.0);
            self.cv.text(&gt, "Нова колонка: перетягніть картку сюди", 12.0, (hl - th) / 2.0, gw - 24.0);
        }
        for p in &placed {
            if part.is_some() && !redraw.contains(&p.idx) {
                continue;
            }
            if !p.ch.plain {
                self.cv.chrome_colors();
                self.cv.ox = 0.0;
                self.cv.oy = 0.0;
                if let Some(k) = self.cards[p.idx].pulse().filter(|_| !self.edit) {
                    // м'яке «дихання» бурштином: світло скоро вимкнуть
                    let fade = |a: f32| -> Col {
                        let mut c = hex(WARN);
                        c[3] = (a * k.clamp(0.0, 1.0)).round() as u8;
                        c
                    };
                    self.cv.rect(p.x, p.y, p.w, p.h, 10.0, fade(34.0));
                    self.cv.rect_line(p.x, p.y, p.w, p.h, 10.0, fade(200.0), 2.0);
                }
            }
            if part.is_some() && !redraw_content.contains(&p.idx) {
                continue;
            }
            let (cx, cy) = (p.x + p.ch.border + p.ch.pad[0], p.y + p.ch.border + p.ch.pad[1]);
            self.cv.recolor = (light || self.cv.pal.is_some()) && self.cards[p.idx].themed();
            if let Some(t) = &p.title {
                self.cv.ox = cx;
                self.cv.oy = cy;
                self.cv.text(&T::new(9.5).semi().c("#9DB2C5").trim(), t, 0.0, 0.0, p.content_w);
            }
            let inner = p.h - 2.0 * p.ch.border - p.ch.pad[1] - p.ch.pad[3] - p.head_h;
            let off = if self.cards[p.idx].vcenter() { ((inner - p.c_h) / 2.0).max(0.0) } else { 0.0 };
            self.cv.fill_h = inner;
            self.cv.ox = cx;
            self.cv.oy = cy + p.head_h + off;
            self.cv.card = p.idx;
            self.cards[p.idx].content(&mut self.cv, p.content_w, &self.env);
        }
        self.cv.chrome_colors();
        if let Some((fi, t0)) = self.flash {
            let e = t0.elapsed().as_millis() as f32;
            if e < 1500.0 {
                if let Some(p) = placed.iter().find(|p| p.idx == fi) {
                    // два м'яких удари: картка «пульсує» акцентом і згасає
                    let k = (1.0 - e / 1500.0) * (0.65 + 0.35 * (e / 120.0).cos());
                    let a = (k.clamp(0.0, 1.0) * 255.0) as u8;
                    self.cv.ox = 0.0;
                    self.cv.oy = 0.0;
                    self.cv.rect(p.x, p.y, p.w, p.h, 10.0, hex(&format!("#{:02X}47A8FF", a / 4)));
                    self.cv.rect_line(p.x, p.y, p.w, p.h, 10.0, hex(&format!("#{:02X}9AD0FF", a)), 2.5);
                }
            }
        }
        if let Some(cd) = &self.cdrag {
            if let Some((t, after)) = cd.drop {
                if let Some(p) = placed.iter().find(|p| p.idx == t) {
                    self.cv.ox = 0.0;
                    self.cv.oy = 0.0;
                    // мітка посередині проміжку між картками (6 px по вертикалі, 8 по горизонталі): м'яке сяйво, лінія й круглі кінці
                    let (glow, core, dot) = (hex("#4047A8FF"), hex("#47A8FF"), hex("#CFE6FF"));
                    if self.env.horiz {
                        let x = (if after { p.x + p.w + 4.0 } else { p.x - 4.0 }).max(2.0);
                        let (y0, y1) = (p.y + 4.0, p.y + p.h - 4.0);
                        self.cv.rect(x - 4.0, y0, 8.0, y1 - y0, 4.0, glow);
                        self.cv.rect(x - 2.0, y0, 4.0, y1 - y0, 2.0, core);
                        self.cv.circle(x, y0, 3.5, dot);
                        self.cv.circle(x, y1, 3.5, dot);
                    } else {
                        let y = (if after { p.y + p.h + 3.0 } else { p.y - 3.0 }).max(2.0);
                        let (x0, x1) = (p.x + 6.0, p.x + p.w - 6.0);
                        self.cv.rect(x0, y - 4.0, x1 - x0, 8.0, 4.0, glow);
                        self.cv.rect(x0, y - 2.0, x1 - x0, 4.0, 2.0, core);
                        self.cv.circle(x0, y, 3.5, dot);
                        self.cv.circle(x1, y, 3.5, dot);
                    }
                }
            }
        }
        self.cv.clear_clip();
        if part.is_none() && self.peek.is_some() {
            // тонка рамка: віджет піднято тимчасово
            self.cv.ox = 0.0;
            self.cv.oy = 0.0;
            self.cv.card = usize::MAX;
            // по краях карток, а не вікна: у вікні праворуч і знизу є ще проміжок після останньої картки, і рамка виходила зсунутою
            let (fw, fh) = placed.iter().fold((0.0f32, 0.0f32), |m, p| (m.0.max(p.x + p.w), m.1.max(p.y + p.h)));
            self.cv.rect_line(0.0, 0.0, fw, fh, 10.0, hex(if light { "#661767C2" } else { "#5547A8FF" }), 1.5);
            self.cv.card = 0;
        }
        if part.is_none() {
            self.pick_help();
            self.draw_panel(light);
            self.draw_help(light);
            self.draw_actions(light);
            self.draw_undo(light);
        }
        // панель кнопок: у спокої лише тонка «ручка» по верхньому краю; розкривається, коли курсор біля верхнього краю справа
        if part.is_none() && self.inside && self.env.cfg.b("hoverBar", true) && self.cdrag.is_none() && self.drag.is_none() {
            let sc = self.cv.s;
            let lw = self.wpx as f32 / sc;
            let (bw, n) = (20.0f32, 3);
            let pw = bw * n as f32 + 2.0 * (n as f32 - 1.0) + 8.0;
            let (px, py) = (lw - pw - 6.0, 3.0);
            self.cv.ox = 0.0;
            self.cv.oy = 0.0;
            self.cv.card = usize::MAX;
            if !self.bar_open {
                self.cv.rect(px + pw / 2.0 - 14.0, 2.0, 28.0, 4.0, 2.0, hex(if self.upd.is_some() { "#99FFB020" } else { "#55FFFFFF" }));
            } else {
                self.cv.rect(px, py, pw, 24.0, 12.0, hex("#EB0E1620"));
                self.cv.rect_line(px, py, pw, 24.0, 12.0, hex("#50FFFFFF"), 1.0);
                let spin = self.refresh_until.map_or(false, |t| Instant::now() < t);
                let items: [(&str, &str, bool); 3] = [("\u{E72C}", "Оновити все", spin), ("\u{E70F}", "Перетягувати картки", self.edit), ("\u{E712}", "Меню", false)];
                for (i, (g, tip, on)) in items.iter().enumerate() {
                    let bx = px + 4.0 + i as f32 * (bw + 2.0);
                    let id = i as i32 + 1;
                    let hov = self.cv.hov(id);
                    if hov || *on {
                        self.cv.circle(bx + bw / 2.0, py + 12.0, 10.0, hex(if *on { "#5047A8FF" } else { "#38FFFFFF" }));
                    }
                    let t = T::new(12.0).mdl().c(if *on { "#9AD0FF" } else if hov { "#FFFFFF" } else { "#B8C7D6" }).center();
                    let th = self.cv.line_h(&t);
                    self.cv.text(&t, g, bx, py + (24.0 - th) / 2.0, bw);
                    self.cv.hit(bx, py + 2.0, bw, 20.0, id);
                    if id == 3 && self.upd.is_some() {
                        self.cv.circle(bx + bw - 4.0, py + 5.0, 3.5, hex("#FFFFB020"));
                    }
                    if hov {
                        let tt = T::new(10.0).c("#DDE7F0");
                        let tip = &if id == 3 && self.upd.is_some() { format!("{tip} · є оновлення") } else { tip.to_string() };
                        let tw = self.cv.width(&tt, tip) + 14.0;
                        let tx = (bx + bw / 2.0 - tw / 2.0).clamp(2.0, lw - tw - 2.0);
                        self.cv.rect(tx, py + 29.0, tw, 20.0, 6.0, hex("#F0101923"));
                        self.cv.rect_line(tx, py + 29.0, tw, 20.0, 6.0, hex("#40FFFFFF"), 1.0);
                        self.cv.text(&tt, tip, tx + 7.0, py + 29.0 + (20.0 - self.cv.line_h(&tt)) / 2.0, tw);
                    }
                }
            }
            self.cv.card = 0;
        }
        self.placed = placed;
        unsafe { self.present(dirty_rect) };
    }

    /// тло карток: тінь, скло, рамка стану, вигляд у режимі перетягування
    pub(crate) fn draw_base(&mut self, placed: &[Placed], light: bool, ga: u8, shadow_n: i32, shadow_a: u8) {
        for p in placed {
            let warn = self.cards[p.idx].warn();
            if !p.ch.plain {
                self.cv.chrome_colors();
                let bg = match (p.ch.bg, light) {
                    (Some(c), false) => c,
                    // власний фон (тривога) у світлій темі: пастельний відтінок того ж кольору
                    (Some(c), true) => [(255.0 - (255.0 - c[0] as f32) * 0.22) as u8, (255.0 - (255.0 - c[1] as f32) * 0.22) as u8, (255.0 - (255.0 - c[2] as f32) * 0.22) as u8, 0xE0],
                    (None, false) => {
                        let mut c = hex("#121C27");
                        c[3] = if self.cv.pal.map_or(false, |p| p.is_light()) { ga.saturating_add(30) } else { ga };
                        c
                    }
                    (None, true) => {
                        let mut c = hex("#F6F8FB");
                        c[3] = ga.saturating_add(30);
                        c
                    }
                };
                self.cv.ox = 0.0;
                self.cv.oy = 0.0;
                // глибина: м'яка тінь знизу, скло і тонкий світлий відблиск по верхній грані
                for k in (0..shadow_n).rev() {
                    let e = k as f32 * 0.9;
                    self.cv.rect(p.x - e, p.y + 1.5 - e * 0.4, p.w + 2.0 * e, p.h + 2.0 * e, 10.0 + e, [0, 0, 0, shadow_a]);
                }
                self.cv.rect(p.x, p.y, p.w, p.h, 10.0, bg);
                self.cv.rect(p.x + 8.0, p.y + 1.0, p.w - 16.0, 1.0, 0.5, hex(if light { "#99FFFFFF" } else { "#1EFFFFFF" }));
                self.cv.rect_line(p.x, p.y, p.w, p.h, 10.0, hex(if light { "#30000000" } else { "#30FFFFFF" }), p.ch.border.max(1.0));
                if warn > 0 {
                    // стан картки видно й без рамки: легка заливка кольором стану
                    self.cv.rect(p.x, p.y, p.w, p.h, 10.0, hex(if warn >= 2 { "#16FF5A4D" } else { "#12FFB547" }));
                    self.cv.rect_line(p.x, p.y, p.w, p.h, 10.0, hex(if warn >= 2 { BAD } else { WARN }), 2.0);
                }
                if warn == 0 && self.edit {
                    self.cv.rect(p.x, p.y, p.w, p.h, 10.0, hex("#1447A8FF"));
                    self.cv.rect_line(p.x, p.y, p.w, p.h, 10.0, hex("#47A8FF"), 1.5);
                    // «ручка»: три крапки зверху по центру, картку можна взяти
                    for k in -1..=1 {
                        self.cv.circle(p.x + p.w / 2.0 + k as f32 * 6.0, p.y + 5.0, 1.4, hex("#9AD0FF"));
                    }
                }
            }
        }
    }

    /// чи можна перемалювати лише одну картку: нічого, крім неї, не змінилося і поверх карток немає накладок
    pub(crate) fn can_partial(&self, pi: usize, placed: &[Placed], wpx: i32, hpx: i32, s: f32) -> bool {
        let quiet = self.peek.is_none()
            && self.cdrag.is_none()
            && self.drag.is_none()
            && self.slider_drag.is_none()
            && !self.edit
            && !self.ghost
            && self.undo.is_none()
            && self.card_hover.is_none()
            && self.flash.map_or(true, |f| f.1.elapsed().as_millis() >= 1600);
        if !quiet || self.bits.is_null() || self.frames == 0 || wpx != self.wpx || hpx != self.hpx || (s - self.cv.s).abs() > 1e-6 || placed.len() != self.placed.len() {
            return false;
        }
        let same = placed.iter().zip(self.placed.iter()).all(|(a, b)| a.idx == b.idx && a.x == b.x && a.y == b.y && a.w == b.w && a.h == b.h);
        let Some(p) = placed.iter().find(|p| p.idx == pi) else { return false };
        same && (!self.inside || p.y * s > 60.0)
    }

    pub(crate) unsafe fn present(&mut self, dirty: Option<(i32, i32, i32, i32)>) {
        let src = self.cv.pm.data();
        let dst = std::slice::from_raw_parts_mut(self.bits, src.len());
        let (r0, r1) = match dirty {
            Some((_, y0, _, y1)) => ((y0 as usize * self.wpx as usize * 4).min(src.len()), (y1 as usize * self.wpx as usize * 4).min(src.len())),
            None => (0, src.len()),
        };
        for (d, s) in dst[r0..r1].chunks_exact_mut(4).zip(src[r0..r1].chunks_exact(4)) {
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = s[3];
        }
        let size = SIZE { cx: self.wpx, cy: self.hpx };
        let src_pt = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: (self.env.cfg.f("opacity", 1.0).clamp(0.05, 1.0) * 255.0) as u8, AlphaFormat: AC_SRC_ALPHA as u8 };
        for (i, hw) in self.wins.iter().enumerate() {
            let (x, y) = self.win_pos(i, self.wpx, self.hpx);
            let pt = POINT { x, y };
            if let Some((x0, y0, x1, y1)) = dirty {
                let rc = RECT { left: x0, top: y0, right: x1, bottom: y1 };
                let info = UPDATELAYEREDWINDOWINFO {
                    cbSize: std::mem::size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
                    hdcDst: HDC::default(),
                    pptDst: &pt,
                    psize: &size,
                    hdcSrc: self.memdc,
                    pptSrc: &src_pt,
                    crKey: COLORREF(0),
                    pblend: &blend,
                    dwFlags: ULW_ALPHA,
                    prcDirty: &rc,
                };
                let _ = UpdateLayeredWindowIndirect(*hw, &info);
            } else {
                let _ = UpdateLayeredWindow(*hw, None, Some(&pt), Some(&size), Some(self.memdc), Some(&src_pt), COLORREF(0), Some(&blend), ULW_ALPHA);
            }
        }
        self.frames += 1;
    }
}
