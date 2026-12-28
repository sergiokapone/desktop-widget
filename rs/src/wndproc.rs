//! Обробка повідомлень вікна.

use super::*;

pub(crate) unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_MENUDRAG {
        return shell::on_menu_drag(wp, lp); // меню відкрите зсередини run_menu, тож APP тут уже позичений
    }
    if msg == shell::taskbar_msg() && msg != 0 {
        shell::TRAY_LOST.store(true, std::sync::atomic::Ordering::SeqCst); // значок поверне housekeeping
    }
    let handled = APP.with(|cell| -> Option<LRESULT> {
        let mut g = cell.try_borrow_mut().ok()?;
        let app = g.as_mut()?;
        if msg == WM_MOUSEMOVE && wp.0 & 1 == 0 {
            app.release_lost(); // MK_LBUTTON немає, а перетягування ще триває
        }
        match msg {
            WM_TIMER => {
                app.peek_tick();
                let now = Local::now();
                if now.second() != app.last_sec {
                    app.last_sec = now.second();
                    app.drain(); // відповіді, що прийшли, поки було відкрите меню чи вікно із запитанням
                    app.do_tick();
                    app.render();
                } else if {
                    let dirt: Vec<usize> = (0..app.cards.len()).filter(|&i| app.visible(i) && app.cards[i].dirty()).collect();
                    if dirt.len() == 1 {
                        app.part = Some(dirt[0]);
                    }
                    !dirt.is_empty()
                } {
                    app.render();
                } else if app.flash.map_or(false, |f| f.1.elapsed().as_millis() < 1600) {
                    app.render();
                } else if app.undo.as_ref().map_or(false, |u| u.2.elapsed().as_secs() >= 6) {
                    app.undo = None;
                    app.render();
                } else if app.card_hover.map_or(false, |(_, t)| {
                    let ms = t.elapsed().as_millis() as i64;
                    let d = app.env.cfg.i("actionDelayMs", 350);
                    ms >= d && ms < d + 220
                }) {
                    app.render(); // fade-in значка дії
                } else if app.card_hover.map_or(false, |(_, t)| {
                    let ms = t.elapsed().as_millis() as i64;
                    let d = app.env.cfg.i("detailsDelayMs", 600);
                    app.env.cfg.b("cardDetails", true) && ms >= d && ms < d + 220
                }) {
                    app.render(); // поява панелі подробиць
                }
                Some(LRESULT(0))
            }
            WM_HOTKEY => {
                app.toggle_peek();
                Some(LRESULT(0))
            }
            WM_COPYDATA => {
                let d = &*(lp.0 as *const windows::Win32::System::DataExchange::COPYDATASTRUCT);
                if d.dwData != crate::settings::PREVIEW_MSG || d.lpData.is_null() {
                    return None;
                }
                app.set_preview(std::slice::from_raw_parts(d.lpData as *const u8, d.cbData as usize), wp.0 as isize);
                Some(LRESULT(1))
            }
            WM_APP => {
                if app.drain() {
                    app.env.now = Local::now();
                    app.render();
                    app.housekeeping_toasts();
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE if app.slider_drag.is_some() => {
                if let Some((c, lo, hi, x0, x1)) = app.slider_drag {
                    let x = (lp.0 & 0xFFFF) as i16 as f32;
                    let t = ((x - x0) / (x1 - x0)).clamp(0.0, 1.0);
                    let id = lo + (t * (hi - lo) as f32).round() as i32;
                    app.cards[c].click(id, &mut app.env);
                    app.render();
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE if app.cdrag.is_some() => {
                app.update_drop(lp);
                app.render();
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE if app.drag.is_some() => {
                app.drag_move();
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut tme);
                let h = app.hit(lp);
                // панель розкривається біля верхнього краю справа (120x16 логічних px) і тримається, поки курсор над нею
                let sc = app.cv.s.max(0.1);
                let (mx, my) = (((lp.0 & 0xFFFF) as i16 as f32) / sc, (((lp.0 >> 16) & 0xFFFF) as i16 as f32) / sc);
                let lw = app.wpx as f32 / sc;
                let in_zone = mx >= lw - 120.0 && my <= 16.0;
                let in_bar = app.bar_open && mx >= lw - 90.0 && my <= 34.0;
                let open = in_zone || in_bar;
                let ch = app.card_at(((lp.0 & 0xFFFF) as i16) as f32, (((lp.0 >> 16) & 0xFFFF) as i16) as f32);
                let ch_changed = ch != app.card_hover.map(|c| c.0);
                if ch_changed {
                    if let Some(rc) = app.panel_rc.take() {
                        app.panel_gone = Some((rc, Instant::now()));
                    }
                    app.card_hover = ch.map(|i| (i, Instant::now()));
                }
                if h != app.hover || !app.inside || open != app.bar_open || ch_changed {
                    app.hover = h;
                    app.inside = true;
                    app.bar_open = open;
                    app.render();
                }
                Some(LRESULT(0))
            }
            0x02A3 => {
                app.card_hover = None;
                if app.hover.is_some() || app.inside {
                    app.hover = None;
                    app.inside = false;
                    app.bar_open = false;
                    app.render();
                }
                Some(LRESULT(0))
            }
            WM_SETCURSOR => {
                if (lp.0 & 0xFFFF) as u32 == HTCLIENT {
                    let id = if app.hover.is_some() { IDC_HAND } else { IDC_ARROW };
                    if let Ok(c) = LoadCursorW(None, id) {
                        SetCursor(Some(c));
                    }
                    return Some(LRESULT(1));
                }
                None
            }
            WM_LBUTTONDOWN => {
                let (x, y) = ((lp.0 & 0xFFFF) as i16 as f32, ((lp.0 >> 16) & 0xFFFF) as i16 as f32);
                if let Some((r, t)) = app.panel_gone.take() {
                    let (lx, ly) = (x / app.cv.s.max(0.1), y / app.cv.s.max(0.1));
                    if t.elapsed().as_millis() < 400 && lx >= r.0 && lx < r.0 + r.2 && ly >= r.1 && ly < r.1 + r.3 {
                        return Some(LRESULT(0));
                    }
                }
                if app.edit && !matches!(app.hit(lp), Some((usize::MAX, _))) {
                    app.edit_until = Instant::now() + std::time::Duration::from_secs(120);
                    if let Some(i) = app.card_at(x, y) {
                        app.cdrag = Some(CDrag { idx: i, moved: false, drop: None });
                        let _ = SetCapture(hwnd);
                    }
                } else if let Some((usize::MAX, id)) = app.hit(lp) {
                    match id {
                        1 => {
                            app.refresh_until = Some(Instant::now() + std::time::Duration::from_millis(1200));
                            app.on_menu(shell::ID_REFRESH);
                        }
                        2 => {
                            app.on_menu(shell::ID_EDIT);
                        }
                        9101 => {
                            if let Some((k, _, _)) = app.undo.take() {
                                app.env.cfg.v["show"][&k] = serde_json::json!(true);
                                app.save();
                            }
                        }
                        _ => app.pending_menu = true,
                    }
                    app.render();
                } else if let Some((c, id)) = app.hit(lp).filter(|h| h.1 >= 9000) {
                    app.act_down = Some((c, id)); // дію виконаємо при відпусканні на тому самому значку
                    let _ = SetCapture(hwnd);
                } else if let Some((c, id)) = app.hit(lp) {
                    if let Some((lo, hi)) = app.cards[c].slider_range(id) {
                        let x0 = app.cv.hits.iter().filter(|h| h.card == c && h.id >= lo && h.id <= hi).map(|h| h.x0).fold(f32::MAX, f32::min);
                        let x1 = app.cv.hits.iter().filter(|h| h.card == c && h.id >= lo && h.id <= hi).map(|h| h.x1).fold(f32::MIN, f32::max);
                        if x1 > x0 {
                            app.slider_drag = Some((c, lo, hi, x0, x1));
                            let _ = SetCapture(hwnd);
                        }
                    }
                    app.cards[c].click(id, &mut app.env);
                    if id >= 100 && app.cards[c].key() == "windows" {
                        app.end_peek(); // обране вікно не має лишитися під піднятим віджетом
                    }
                    app.env.now = Local::now();
                    app.render();
                } else if !app.env.cfg.b("locked", false) {
                    let mut cur = POINT::default();
                    let _ = GetCursorPos(&mut cur);
                    let win = app.wins.iter().position(|h| *h == hwnd).unwrap_or(0);
                    app.drag = Some(Drag { cur0: cur, pos0: app.win_pos(win, app.wpx, app.hpx), win, moved: false });
                    let _ = SetCapture(hwnd);
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let _ = ReleaseCapture();
                if let Some((c, _, _, _, _)) = app.slider_drag.take() {
                    app.cards[c].drag_end(&mut app.env);
                    app.render();
                    return Some(LRESULT(0));
                }
                if let Some(d) = app.act_down.take() {
                    if app.hit(lp) == Some(d) && d.1 == 9100 {
                        let key = app.cards[d.0].key();
                        let name = if key.starts_with("phone") { app.cards[d.0].title().unwrap_or_else(|| shell::card_name(&key)) } else { shell::card_name(&key) };
                        app.env.cfg.v["show"][&key] = serde_json::json!(false);
                        app.card_hover = None;
                        app.undo = Some((key, name, Instant::now()));
                        app.save();
                        app.render(); // картка зникає одразу, а не з наступною секундою
                    } else if app.hit(lp) == Some(d) {
                        let key = app.cards[d.0].key();
                        if let Some(a) = actions::for_card(&key, &app.env).get((d.1 - 9000) as usize) {
                            app.env.log(&format!("дія {key}: {}", a.target));
                            shell::open_target(&a.target);
                            app.end_peek();
                        }
                    }
                    return Some(LRESULT(0));
                }
                if std::mem::take(&mut app.pending_menu) {
                    if app.run_menu(hwnd) {
                        PostQuitMessage(0);
                    }
                    return Some(LRESULT(0));
                }
                if app.cdrag.is_some() {
                    app.apply_drop();
                    app.render();
                }
                app.drag_end();
                Some(LRESULT(0))
            }
            // вихід із Windows: запис екрана треба встигнути завершити, тож просимо систему зачекати
            WM_QUERYENDSESSION => {
                if app.cards.iter().any(|c| c.key() == "rec" && c.busy()) {
                    let _ = windows::Win32::System::Shutdown::ShutdownBlockReasonCreate(hwnd, w!("Зберігаю запис екрана"));
                }
                Some(LRESULT(1))
            }
            WM_ENDSESSION => {
                if wp.0 != 0 {
                    for i in 0..app.cards.len() {
                        app.cards[i].shutdown(&app.env);
                    }
                }
                let _ = windows::Win32::System::Shutdown::ShutdownBlockReasonDestroy(hwnd);
                Some(LRESULT(0))
            }
            shell::WM_TRAY => {
                match (lp.0 & 0xFFFF) as u32 {
                    WM_LBUTTONUP => app.toggle_peek(),
                    WM_RBUTTONUP => {
                        if app.run_menu(hwnd) {
                            PostQuitMessage(0);
                        }
                        // меню активувало віджет і підняло його: повертаємо на місце, якщо підйом не просили
                        if app.peek.is_none() && !app.top && !app.pinned {
                            app.z(if app.desk_up { HWND_TOPMOST } else { HWND_BOTTOM });
                        }
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let mut pt = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 };
                let _ = ScreenToClient(hwnd, &mut pt);
                if let Some(c) = app.card_at(pt.x as f32, pt.y as f32) {
                    let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as i32;
                    app.cards[c].wheel(delta, &mut app.env);
                    app.env.now = Local::now();
                    app.render();
                }
                Some(LRESULT(0))
            }
            WM_RBUTTONUP => {
                if app.run_menu(hwnd) {
                    PostQuitMessage(0);
                }
                Some(LRESULT(0))
            }
            WM_NCHITTEST => Some(LRESULT(HTCLIENT as isize)),
            _ => None,
        }
    });
    match handled {
        Some(r) => r,
        None => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
