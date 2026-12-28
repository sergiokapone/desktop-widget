//! Розкладка карток і поверхня вікна.

use super::*;

impl App {
    /// Розкладка двох колонок (логічні координати): повертає розміщення карток і розмір вікна
    pub(crate) fn layout(&mut self) -> (Vec<Placed>, f32, f32) {
        let cw = self.env.cfg.width();
        let col_w = cw + 8.0;
        let horiz = self.env.horiz;
        let mut cols: Vec<Vec<Placed>> = (0..NCOL).map(|_| Vec::new()).collect(); // за номером колонки: 0 = права, 1 = ліва, 2.. = лівіше
        self.cv.dry = true;
        self.ghost = false;
        self.cv.fill_h = 0.0;
        // порожня колонка посередині (напр. у «left» лише приховані картки, а «far» заповнена) блокувала і «Нову колонку», і автоперенос,
        // бо вони працюють лише коли порожня крайня. Тому колонки з видимими картками стискаємо до 0,1,2 без дірок
        if !horiz {
            let mut used: Vec<u8> = self.order.iter().filter(|(i, _)| self.visible(*i)).map(|(_, c)| *c).collect();
            used.sort_unstable();
            used.dedup();
            if used.iter().enumerate().any(|(n, c)| *c as usize != n) {
                for (_, c) in self.order.iter_mut() {
                    if let Some(n) = used.iter().position(|u| u == c) {
                        *c = n as u8;
                    }
                }
            }
        }
        let order = self.order.clone();
        for (idx, col) in order {
            if !self.visible(idx) {
                continue;
            }
            let ch = self.cards[idx].chrome();
            let title = self.cards[idx].title();
            let pad = ch.pad;
            let card_w = if horiz && self.cards[idx].wide(&self.env) { 2.0 * cw + 8.0 } else { cw };
            let content_w = card_w - 2.0 * ch.border - pad[0] - pad[2];
            self.cv.card = idx;
            let c_h = self.cards[idx].content(&mut self.cv, content_w, &self.env);
            let head_h = match &title {
                Some(_) => 16.0,
                None => 0.0,
            };
            let h = (c_h + head_h + pad[1] + pad[3] + 2.0 * ch.border).round();
            // у горизонтальному режимі лише два ряди: права колонка = верхній ряд, решта = нижній
            let slot = if horiz { (col as usize).min(1) } else { (col as usize).min(NCOL - 1) };
            cols[slot].push(Placed { idx, x: 0.0, y: 0.0, w: card_w, h, head_h, content_w, ch, title, c_h, left: col != 0 });
        }
        self.cv.dry = false;
        // замість стискання всього віджета: якщо колонки не влазять у висоту екрана, останні картки найвищої колонки переходять у третю (крайню ліву).
        // Лише коли користувач сам нічого не поклав у третю колонку; у режимі перетягування показуємо справжній порядок. Вимкнути: "autoColumn": false
        if !horiz && !self.edit && cols[NCOL - 1].is_empty() && self.env.cfg.b("autoColumn", true) {
            let m = &self.mons[self.main_mon];
            let avail = ((m.wa.bottom - self.anchor.1) as f32 - 14.0 * self.dpi) / self.dpi;
            let hh = |c: &Vec<Placed>| c.iter().map(|p| p.h + 6.0).sum::<f32>();
            let mut moved = false;
            self.spilled.clear();
            if avail > 300.0 {
                loop {
                    let (h0, h1) = (hh(&cols[0]), hh(&cols[1]));
                    let (src, hm) = if h1 >= h0 { (1, h1) } else { (0, h0) };
                    if hm <= avail || cols[src].len() <= 1 {
                        break;
                    }
                    let last_h = cols[src].last().map_or(0.0, |p| p.h + 6.0);
                    if hh(&cols[NCOL - 1]) + last_h > avail {
                        break;
                    }
                    if let Some(p) = cols[src].pop() {
                        self.spilled.push(p.idx);
                        cols[NCOL - 1].insert(0, p);
                    }
                    moved = true;
                }
                // вирівнювання: переносимо далі, поки це зменшує різницю між найвищою колонкою й третьою
                while moved {
                    let (h0, h1) = (hh(&cols[0]), hh(&cols[1]));
                    let (src, hm) = if h1 >= h0 { (1, h1) } else { (0, h0) };
                    let hf = hh(&cols[NCOL - 1]);
                    let last_h = cols[src].last().map_or(0.0, |p| p.h + 6.0);
                    if cols[src].len() <= 1 || hf + last_h >= hm - last_h {
                        break;
                    }
                    if let Some(p) = cols[src].pop() {
                        self.spilled.push(p.idx);
                        cols[NCOL - 1].insert(0, p);
                    }
                }
            }
        }
        if horiz {
            // два ряди (WrapPanel): основні картки зверху, додаткові знизу; ширина ряду в «одиницях» картки, широкі займають дві
            let units = |p: &Placed| if p.w > cw + 1.0 { 2 } else { 1 };
            let ncols = match self.env.cfg.i("columns", 0) {
                n if n > 0 => n as usize,
                _ => cols.iter().map(|r| r.iter().map(units).sum::<usize>()).max().unwrap_or(1).max(1),
            };
            let row_w = ncols as f32 * col_w;
            let mut y = 0.0;
            let mut all = Vec::new();
            for k in [0usize, 1usize] {
                let row = std::mem::take(&mut cols[k]);
                let mut line: Vec<Placed> = Vec::new();
                let mut x = 0.0;
                let flush = |line: &mut Vec<Placed>, y: &mut f32, all: &mut Vec<Placed>, end: f32| {
                    if line.is_empty() {
                        return;
                    }
                    // короткий ряд закінчується там само, де довгий: остання картка добирає ширини
                    if let Some(l) = line.last_mut() {
                        let missing = row_w - end;
                        if missing > 0.5 {
                            l.w += missing;
                            l.content_w += missing;
                        }
                    }
                    let lh = line.iter().fold(0.0f32, |a, p| a.max(p.h));
                    for mut p in line.drain(..) {
                        p.y = *y;
                        p.h = lh;
                        all.push(p);
                    }
                    *y += lh + 8.0;
                };
                for mut p in row {
                    let slot = units(&p) as f32 * col_w;
                    if x + slot > row_w + 0.5 && !line.is_empty() {
                        flush(&mut line, &mut y, &mut all, x);
                        x = 0.0;
                    }
                    p.x = x;
                    x += slot;
                    line.push(p);
                }
                flush(&mut line, &mut y, &mut all, x);
            }
            return (all, row_w, y.max(10.0));
        }
        // зліва направо: найбільший номер колонки першим; у режимі перетягування порожня крайня ліва колонка лишається місцем для скидання
        self.ghost = self.edit && cols[NCOL - 1].is_empty();
        let mut x = if self.ghost { col_w } else { 0.0 };
        let mut heights = vec![0.0f32; NCOL];
        let mut ncols = if self.ghost { 1 } else { 0 };
        for k in (0..NCOL).rev() {
            if cols[k].is_empty() {
                continue;
            }
            let mut y = 0.0;
            for p in cols[k].iter_mut() {
                p.x = x;
                p.y = y;
                y += p.h + 6.0;
            }
            heights[k] = y;
            x += col_w;
            ncols += 1;
        }
        // коротша колонка добирає висоти: її остання картка розтягується до низу
        let hmax = heights.iter().cloned().fold(0.0f32, f32::max);
        if ncols > 1 {
            for k in 0..NCOL {
                let d = hmax - heights[k];
                if cols[k].is_empty() || d <= 1.0 {
                    continue;
                }
                if d <= 60.0 {
                    // невелика різниця: добирає остання картка
                    if let Some(l) = cols[k].last_mut() {
                        l.h += d;
                    }
                } else {
                    // велика різниця: порівну між усіма картками колонки, щоб одна не ставала гігантською
                    let per = d / cols[k].len() as f32;
                    let mut y = 0.0;
                    for p in cols[k].iter_mut() {
                        p.h += per;
                        p.y = y;
                        y += p.h + 6.0;
                    }
                }
            }
        }
        let mut all = Vec::new();
        for c in cols {
            all.extend(c);
        }
        (all, ncols.max(1) as f32 * col_w, hmax.max(10.0))
    }

    pub(crate) fn win_pos(&self, i: usize, wpx: i32, hpx: i32) -> (i32, i32) {
        if i == 0 {
            return self.anchor;
        }
        let m = &self.mons[self.main_mon];
        let (relx, rely) = (self.anchor.0 - m.wa.left, self.anchor.1 - m.wa.top);
        let wa = self.mons.iter().enumerate().filter(|(j, _)| *j != self.main_mon).map(|(_, m)| m.wa).nth(i - 1).unwrap();
        ((wa.left + relx).clamp(wa.left, (wa.right - wpx).max(wa.left)), (wa.top + rely).clamp(wa.top, (wa.bottom - hpx).max(wa.top)))
    }

    pub(crate) fn ensure_surface(&mut self, wpx: i32, hpx: i32) {
        if wpx == self.wpx && hpx == self.hpx && !self.bits.is_null() {
            return;
        }
        // зміна розміру: прилипле до правого краю лишається прилиплим, і вікно не виходить за межі екрана по горизонталі.
        // Вертикально нічого не зсуваємо: від anchor.1 залежить доступна висота для масштабу, інакше масштаб "гойдається"
        {
            let wa = self.mons[self.main_mon].wa;
            let tol = (12.0 * self.dpi) as i32;
            if self.wpx > 0 && self.anchor.0 + self.wpx >= wa.right - tol {
                self.anchor.0 = wa.right - wpx;
            }
            self.anchor.0 = self.anchor.0.min(wa.right - wpx).max(wa.left);
            self.anchor.1 = self.anchor.1.max(wa.top);
        }
        unsafe {
            let screen = GetDC(None);
            let mut bi = BITMAPINFO::default();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = wpx;
            bi.bmiHeader.biHeight = -hpx;
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            bi.bmiHeader.biCompression = BI_RGB.0;
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(screen), &bi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            SelectObject(self.memdc, bmp.into());
            if !self.bmp.is_invalid() {
                let _ = DeleteObject(self.bmp.into());
            }
            ReleaseDC(None, screen);
            self.bmp = bmp;
            self.bits = bits as *mut u8;
        }
        self.wpx = wpx;
        self.hpx = hpx;
        self.cv.resize(wpx as u32, hpx as u32);
        for (i, hw) in self.wins.iter().enumerate() {
            let (x, y) = self.win_pos(i, wpx, hpx);
            unsafe {
                let _ = SetWindowPos(*hw, None, x, y, wpx, hpx, SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
    }
}
