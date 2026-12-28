//! Перетягування карток і вікна.

use super::*;

impl App {
    pub(crate) fn save(&mut self) {
        shell::save_cfg(&self.env);
        self.stamp = shell::cfg_stamp(&self.env);
    }

    pub(crate) fn save_placement(&mut self) {
        let keys = |col: u8| -> Vec<serde_json::Value> { self.order.iter().filter(|(_, c)| *c == col).map(|(i, _)| serde_json::Value::String(self.cards[*i].key())).collect() };
        let mut pl = serde_json::json!({ "right": keys(0), "left": keys(1) });
        for (c, name) in COL_NAMES.iter().enumerate().skip(2) {
            let k = keys(c as u8);
            if !k.is_empty() {
                pl[*name] = serde_json::Value::Array(k);
            }
        }
        self.env.cfg.v["placement"] = pl;
        self.save();
    }

    /// перенесення з меню «Віджети»: dst - картка, біля якої скидаємо (-2 = нова крайня ліва колонка)
    pub(crate) fn move_card(&mut self, src: usize, dst: isize, after: bool) {
        let Some(pos) = self.order.iter().position(|(i, _)| *i == src) else { return };
        self.flash = Some((src, Instant::now()));
        let item = self.order.remove(pos);
        if dst < 0 {
            self.order.push((item.0, (NCOL - 1) as u8));
        } else if let Some(tp) = self.order.iter().position(|(i, _)| *i == dst as usize) {
            let col = self.order[tp].1;
            self.order.insert(if after { tp + 1 } else { tp }, (item.0, col));
        } else {
            self.order.insert(pos, item);
            return;
        }
        self.save_placement();
    }

    pub(crate) fn apply_drop(&mut self) {
        let Some(cd) = self.cdrag.take() else { return };
        let (Some((t, after)), true) = (cd.drop, cd.moved) else { return };
        let Some(pos) = self.order.iter().position(|(i, _)| *i == cd.idx) else { return };
        let item = self.order.remove(pos);
        if t == usize::MAX {
            // скидання в порожню крайню ліву колонку
            self.order.push((item.0, (NCOL - 1) as u8));
            self.save_placement();
            return;
        }
        let Some(tp) = self.order.iter().position(|(i, _)| *i == t) else {
            self.order.insert(pos, item);
            return;
        };
        let col = self.order[tp].1;
        self.order.insert(if after { tp + 1 } else { tp }, (item.0, col));
        self.save_placement();
    }

    pub(crate) fn update_drop(&mut self, lp: LPARAM) {
        let x = (lp.0 & 0xFFFF) as i16 as f32 / self.cv.s;
        let y = ((lp.0 >> 16) & 0xFFFF) as i16 as f32 / self.cv.s;
        let Some(cd) = &self.cdrag else { return };
        let me = cd.idx;
        let mut drop = None;
        if self.ghost && x < self.env.cfg.width() + 8.0 {
            drop = Some((usize::MAX, true));
        } else if let Some(p) = self.placed.iter().find(|p| p.idx != me && x >= p.x && x < p.x + p.w && y >= p.y && y < p.y + p.h) {
            drop = Some((p.idx, if self.env.horiz { x > p.x + p.w / 2.0 } else { y > p.y + p.h / 2.0 }));
        } else if let Some(n) = self.placed.iter().filter(|p| p.idx != me).min_by(|a, b| ((a.x + a.w / 2.0 - x).abs()).partial_cmp(&(b.x + b.w / 2.0 - x).abs()).unwrap()) {
            // порожнє місце: у кінець найближчої колонки або на найближче місце за висотою
            let col: Vec<&Placed> = self.placed.iter().filter(|p| p.idx != me && (p.x - n.x).abs() < 1.0).collect();
            if let Some(last) = col.iter().max_by(|a, b| a.y.partial_cmp(&b.y).unwrap()) {
                if y > last.y + last.h {
                    drop = Some((last.idx, true));
                } else if let Some(first) = col.iter().min_by(|a, b| a.y.partial_cmp(&b.y).unwrap()) {
                    if y < first.y {
                        drop = Some((first.idx, false));
                    }
                }
            }
        }
        if let Some(cd) = &mut self.cdrag {
            cd.drop = drop;
            cd.moved = true;
        }
    }

    /// індекси моніторів: основний першим
    pub(crate) fn mon_order(&self) -> Vec<usize> {
        let mut o: Vec<usize> = (0..self.mons.len()).filter(|&i| self.mons[i].primary).collect();
        o.extend((0..self.mons.len()).filter(|&i| !self.mons[i].primary));
        o
    }

    pub(crate) fn mon_menu(&self) -> Vec<(String, bool)> {
        let names = ["Основний", "Другий", "Третій", "Четвертий"];
        self.mon_order().iter().enumerate().map(|(k, &i)| (names.get(k).map(|s| s.to_string()).unwrap_or(format!("Монітор {}", k + 1)), i == self.main_mon)).collect()
    }

    pub(crate) fn mon_at(&self, p: POINT) -> usize {
        self.mons.iter().position(|m| p.x >= m.wa.left && p.x < m.wa.right && p.y >= m.wa.top && p.y < m.wa.bottom).unwrap_or(self.main_mon)
    }

    pub(crate) fn drag_move(&mut self) {
        let Some(d) = &self.drag else { return };
        let mut cur = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut cur);
        }
        let (nx, ny) = (d.pos0.0 + cur.x - d.cur0.x, d.pos0.1 + cur.y - d.cur0.y);
        // простий клік із тремтінням миші не має зсувати віджет до сітки
        if !d.moved && (cur.x - d.cur0.x).abs() <= 3 && (cur.y - d.cur0.y).abs() <= 3 {
            return;
        }
        let mi = self.mon_at(cur);
        let wa = self.mons[mi].wa;
        let (mut rx, mut ry) = ((nx - wa.left) as f64, (ny - wa.top) as f64);
        let g = self.env.cfg.f("grid", 10.0) * self.dpi as f64;
        let th = self.env.cfg.f("snap", 12.0) * self.dpi as f64;
        if g > 0.0 {
            rx = (rx / g).round() * g;
            ry = (ry / g).round() * g;
        }
        let (ww, wh) = (self.wpx as f64, self.hpx as f64);
        let (aw, ah) = ((wa.right - wa.left) as f64, (wa.bottom - wa.top) as f64);
        if th > 0.0 {
            if rx.abs() < th {
                rx = 0.0;
            }
            if (rx + ww - aw).abs() < th {
                rx = aw - ww;
            }
            if ry.abs() < th {
                ry = 0.0;
            }
            if (ry + wh - ah).abs() < th {
                ry = ah - wh;
            }
        }
        rx = rx.clamp(0.0, (aw - ww).max(0.0));
        ry = ry.clamp(0.0, (ah - wh).max(0.0));
        self.main_mon = mi;
        self.anchor = (wa.left + rx as i32, wa.top + ry as i32);
        if let Some(d) = &mut self.drag {
            d.moved = true;
        }
        unsafe { self.present(None) };
    }

    /// Кнопку миші відпустили там, де ми цього не побачили (вікно UAC, Alt+Tab, повз віджет): завершуємо розпочате
    pub(crate) fn release_lost(&mut self) {
        self.pending_menu = false;
        self.act_down = None;
        let slider = self.slider_drag.take();
        if let Some(s) = slider {
            self.cards[s.0].drag_end(&mut self.env);
        }
        if self.cdrag.take().is_some() || slider.is_some() {
            self.render();
        }
        self.drag_end();
    }

    pub(crate) fn drag_end(&mut self) {
        let Some(d) = self.drag.take() else { return };
        if !d.moved {
            return;
        }
        let wa = self.mons[self.main_mon].wa;
        let name = self.mons[self.main_mon].name.clone();
        self.env.cfg.v["monitor"] = serde_json::json!(name);
        self.env.cfg.v["left"] = serde_json::json!(((self.anchor.0 - wa.left) as f32 / self.dpi).round() as i64);
        self.env.cfg.v["top"] = serde_json::json!(((self.anchor.1 - wa.top) as f32 / self.dpi).round() as i64);
        self.save();
        self.env.log(&format!("drag end ({},{}) screen={}", self.anchor.0, self.anchor.1, self.env.cfg.s("monitor", "")));
        if !self.top && !self.pinned {
            self.z(if self.desk_up { HWND_TOPMOST } else { HWND_BOTTOM });
        }
        self.render();
    }
}
