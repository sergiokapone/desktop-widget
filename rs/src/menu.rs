//! Меню трея та його команди.

use super::*;
use crate::gfx::{GLASS, THEMES};

impl App {
    pub(crate) fn menu_state(&self) -> shell::MenuState {
        // порядок як на екрані: спершу права колонка (верхній ряд), потім ліва (нижній); назви телефонів - з іменем
        let mut ord: Vec<(usize, u8)> = self.order.clone();
        ord.sort_by_key(|(_, c)| *c); // стабільно: спершу права колонка, далі лівіші
        let keys = ord
            .iter()
            .map(|(i, col)| {
                let c = &self.cards[*i];
                let k = c.key();
                let label = if k.starts_with("phone") { c.title().unwrap_or_else(|| shell::card_name(&k)) } else { shell::card_name(&k) };
                (*i, k.clone(), label, self.env.cfg.show(&k), *col)
            })
            .collect();
        let led = match self.env.cfg.get("diskLeds") {
            Some(serde_json::Value::Bool(false)) => "off".to_string(),
            Some(serde_json::Value::String(s)) if s == "removable" || s == "off" => s.clone(),
            _ => "all".to_string(),
        };
        shell::MenuState { glass: self.env.cfg.i("glassAlpha", 200), theme: self.env.cfg.s("theme", "auto").to_lowercase(), hover_bar: self.env.cfg.b("hoverBar", true), card_actions: self.env.cfg.b("cardActions", true), no_mouse: self.env.cfg.b("clickThrough", false), details: self.env.cfg.b("cardDetails", true), help: self.env.cfg.b("cardHelp", true), layouts: layouts::list(&self.env.cfg.v), light_sound: self.env.cfg.s("lightSound", "off").to_lowercase(), win_preview: self.env.cfg.s("windowsView", "icons") == "preview", rec_button: cards::rec::button_mode(&self.env.cfg), auto_update: self.env.cfg.b("autoUpdate", false), only_shows: false, pos: None, horiz: self.env.horiz, mons: self.mon_menu(), icons: self.env.root.join("icons"), edit: self.edit, locked: self.env.cfg.b("locked", false), mirror: self.env.cfg.b("mirror", false), keys, drives_show: self.env.cfg.s("drivesShow", "all").to_lowercase(), led_mode: led, update: self.upd.as_ref().map(|u| u.0.clone()), far_empty: !self.order.iter().any(|(_, c)| *c as usize >= NCOL - 1) }
    }

    /// true - віджет закривається
    pub(crate) fn on_menu(&mut self, id: usize) -> bool {
        use shell::*;
        match id {
            0 => {}
            ID_EDIT => {
                if !self.edit && !self.env.horiz && !self.spilled.is_empty() {
                    // що автоматично пішло в третю колонку, у режимі перетягування стає справжнім розташуванням
                    let sp = std::mem::take(&mut self.spilled);
                    for (i, c) in self.order.iter_mut() {
                        if sp.contains(i) {
                            *c = (NCOL - 1) as u8;
                        }
                    }
                    self.save_placement();
                }
                self.edit = !self.edit;
                self.edit_until = Instant::now() + std::time::Duration::from_secs(120);
                self.sync_mouse();
                self.cdrag = None;
            }
            ID_NOMOUSE => {
                let v = !self.env.cfg.b("clickThrough", false);
                self.env.cfg.v["clickThrough"] = serde_json::json!(v);
                self.save();
                self.sync_mouse();
                if v {
                    self.env.toast.push(("Віджет не реагує на мишу".into(), "Повернути: правий клік по значку в треї › «Реакція на мишу»".into()));
                }
            }
            ID_LOCK => {
                let v = !self.env.cfg.b("locked", false);
                self.env.cfg.v["locked"] = serde_json::json!(v);
                self.save();
            }
            i if (ID_MON..ID_MON + 10).contains(&i) => {
                let ord = self.mon_order();
                if i == ID_MON {
                    self.env.cfg.v["mirror"] = serde_json::json!(true);
                } else if let Some(&mi) = ord.get(i - ID_MON - 1) {
                    self.env.cfg.v["mirror"] = serde_json::json!(false);
                    self.env.cfg.v["monitor"] = serde_json::json!(self.mons[mi].name.clone());
                } else {
                    return false;
                }
                self.save();
                restart();
                return true;
            }
            ID_MIRROR => {
                let v = !self.env.cfg.b("mirror", false);
                self.env.cfg.v["mirror"] = serde_json::json!(v);
                self.save();
                restart();
                return true;
            }
            ID_AUTOSTART => set_autostart(!autostart_on()),
            ID_OPENCFG => open_path(&self.env.cfg.path),
            // окремий процес: віджет тим часом живий і показує вибрані кольори; збережене помітить housekeeping
            ID_SETTINGS => {
                let arg = format!("--config={}", self.env.cfg.path.display());
                if let Err(e) = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).args([arg.as_str(), "--settings"]).spawn()) {
                    self.say(&format!("Не вдалось відкрити налаштування: {e}"), MB_OK | MB_ICONWARNING);
                }
            }
            ID_HELP => open_path(std::path::Path::new(HELP_URL)),
            i if (ID_THEME..ID_THEME + THEMES.len()).contains(&i) => {
                let name = THEMES[i - ID_THEME].0;
                self.env.cfg.v["theme"] = serde_json::json!(name);
                if name == "custom" && self.env.cfg.get("themeColors").is_none() {
                    // заготовка, щоб було що правити в config.json
                    self.env.cfg.v["themeColors"] = serde_json::json!({"bg": "#1B1B1D", "text": "#F1EFEA", "accent": "#FFB000"});
                }
                self.save();
            }
            i if (ID_GLASS..ID_GLASS + GLASS.len()).contains(&i) => {
                self.env.cfg.v["glassAlpha"] = serde_json::json!(GLASS[i - ID_GLASS].0);
                self.save();
            }
            ID_ACTIONS => {
                let v = !self.env.cfg.b("cardActions", true);
                self.env.cfg.v["cardActions"] = serde_json::json!(v);
                self.card_hover = None;
                self.save();
            }
            ID_DETAILS | ID_CARDHELP => {
                let k = if id == ID_DETAILS { "cardDetails" } else { "cardHelp" };
                let v = !self.env.cfg.b(k, true);
                self.env.cfg.v[k] = serde_json::json!(v);
                self.card_hover = None;
                self.save();
            }
            ID_HOVERBAR => {
                let v = !self.env.cfg.b("hoverBar", true);
                self.env.cfg.v["hoverBar"] = serde_json::json!(v);
                self.save();
            }
            ID_REFRESH => {
                for c in self.cards.iter_mut() {
                    c.refresh();
                }
                self.env.agenda.refresh();
                self.env.log("refresh all");
                self.do_tick();
            }
            ID_UPDATE => update::check(&self.env),
            ID_UPDATE_NOW => {
                if let Some((v, u)) = self.upd.clone() {
                    self.update_now(v, u);
                }
            }
            // поки config.json пошкоджений, зберегти нічого не можна - кажемо про це, а не вдаємо, що вийшло
            i if (i == ID_LAY_SAVE || (ID_LAY..ID_LAY_DEL + 50).contains(&i)) && self.env.cfg.broken => {
                self.env.toast.push(("Помилка в config.json".into(), CFG_BAD.into()));
            }
            ID_LAY_SAVE => {
                let l = layouts::list(&self.env.cfg.v);
                let start = l.iter().find(|x| x.1).map(|x| x.0.clone()).unwrap_or_else(|| layouts::free_name(&self.env.cfg.v));
                if let Some(name) = layouts::ask_name(&start) {
                    let exists = l.iter().find(|x| x.0 == name);
                    if exists.is_none() && l.len() >= layouts::MAX {
                        self.say("Збережених розташувань забагато, спершу видаліть якесь.", MB_OK | MB_ICONINFORMATION);
                    } else if exists.map_or(true, |x| x.1) || self.say(&format!("«{name}» уже є. Замінити поточним розташуванням?"), MB_YESNO | MB_ICONQUESTION).0 == 6 {
                        layouts::store(&mut self.env.cfg.v, &name);
                        self.save();
                    }
                }
            }
            i if (ID_LAY..ID_LAY + layouts::MAX + 1).contains(&i) => {
                let Some((name, on)) = layouts::list(&self.env.cfg.v).into_iter().nth(i - ID_LAY) else { return false };
                let ask = "Віджет перезапуститься: таймер скинеться, а запис екрана чи скачування перерветься. Продовжити?";
                if !on && (!self.cards.iter().any(|c| c.hold()) || self.say(ask, MB_YESNO | MB_ICONQUESTION).0 == 6) && layouts::apply(&mut self.env.cfg.v, &name) {
                    self.save();
                    self.env.log(&format!("розташування: {name}"));
                    restart();
                    return true;
                }
            }
            i if (ID_LAY_DEL..ID_LAY_DEL + layouts::MAX + 1).contains(&i) => {
                if let Some((name, _)) = layouts::list(&self.env.cfg.v).into_iter().nth(i - ID_LAY_DEL) {
                    if self.say(&format!("Видалити збережене розташування «{name}»?"), MB_YESNO | MB_ICONQUESTION).0 == 6 {
                        layouts::remove(&mut self.env.cfg.v, &name);
                        self.save();
                    }
                }
            }
            i if (ID_LSND..ID_LSND + 3).contains(&i) => {
                let mode = ["off", "beep", "voice"][i - ID_LSND];
                self.env.cfg.v["lightSound"] = serde_json::json!(mode);
                self.save();
                if mode != "off" {
                    cards::light::ring(&self.env, mode); // відразу чути, як це звучатиме
                }
            }
            ID_WVIEW | 231 => {
                self.env.cfg.v["windowsView"] = serde_json::json!(if id == ID_WVIEW { "icons" } else { "preview" });
                self.save();
            }
            i if (ID_RECBTN..ID_RECBTN + 3).contains(&i) => {
                self.env.cfg.v["recButton"] = serde_json::json!(cards::rec::BUTTON_MODES[i - ID_RECBTN]);
                self.save();
            }
            ID_AUTOUPD => {
                let v = !self.env.cfg.b("autoUpdate", false);
                self.env.cfg.v["autoUpdate"] = serde_json::json!(v);
                self.upd_retry = None;
                self.save();
            }
            ID_UPDATE_SKIP => {
                if let Some((v, _)) = self.upd.take() {
                    self.upd_now = false; // якщо вже завантажується - не встановлювати
                    self.upd_ready = None;
                    if let Some(o) = self.env.cfg.v.as_object_mut() {
                        o.insert("skipUpdate".into(), serde_json::Value::String(v));
                    }
                    self.save();
                    self.render();
                }
            }
            ID_RESTART => {
                restart();
                return true;
            }
            ID_EXIT => return true,
            ID_MODE | 301 => {
                if (id == 301) != self.env.horiz {
                    self.switch_layout();
                    return true;
                }
            }
            ID_MOVE => {
                if let Some((src, dst, after)) = shell::take_move() {
                    self.move_card(src, dst, after);
                }
            }
            i if (ID_SHOW..ID_SHOW + 100).contains(&i) => {
                if let Some(c) = self.cards.get(i - ID_SHOW) {
                    let k = c.key();
                    let on = !self.env.cfg.show(&k);
                    self.env.cfg.v["show"][&k] = serde_json::json!(on);
                    self.save();
                }
            }
            ID_LIST | 201 => {
                self.env.cfg.v["drivesShow"] = serde_json::json!(if id == ID_LIST { "all" } else { "removable" });
                self.save();
            }
            ID_LED..=212 => {
                self.env.cfg.v["diskLeds"] = serde_json::json!(["all", "removable", "off"][id - ID_LED]);
                self.save();
            }
            _ => {}
        }
        self.env.now = Local::now();
        self.render();
        false
    }

    /// позиція запам'ятовується окремо для кожного режиму (layoutPos)
    pub(crate) fn switch_layout(&mut self) {
        let (cur, new) = if self.env.horiz { ("horizontal", "vertical") } else { ("vertical", "horizontal") };
        let mut lp = self.env.cfg.v.get("layoutPos").and_then(|v| v.as_object().cloned()).unwrap_or_default();
        let v = &self.env.cfg.v;
        lp.insert(cur.into(), serde_json::json!({ "left": v.get("left").cloned().unwrap_or(serde_json::Value::Null), "top": v.get("top").cloned().unwrap_or(serde_json::Value::Null), "monitor": v.get("monitor").cloned().unwrap_or(serde_json::Value::Null) }));
        let sv = lp.get(new).cloned();
        self.env.cfg.v["layout"] = serde_json::json!(new);
        let obj = self.env.cfg.v.as_object_mut().unwrap();
        match sv {
            Some(sv) if !sv["top"].is_null() => {
                if sv["left"].is_null() {
                    obj.remove("left");
                } else {
                    obj.insert("left".into(), sv["left"].clone());
                }
                obj.insert("top".into(), sv["top"].clone());
                if let Some(m) = sv["monitor"].as_str().filter(|m| !m.is_empty()) {
                    obj.insert("monitor".into(), serde_json::json!(m));
                }
            }
            _ => {
                obj.remove("left");
                obj.insert("top".into(), serde_json::json!(8));
            }
        }
        obj.insert("layoutPos".into(), serde_json::Value::Object(lp));
        self.save();
        shell::restart();
    }

    /// Меню; після перемикання віджета список відкривається знову на тому ж місці, щоб відмітити кілька підряд
    pub(crate) fn run_menu(&mut self, hwnd: HWND) -> bool {
        let st = self.menu_state();
        let (mut id, mut pos) = shell::popup_menu(hwnd, &st);
        loop {
            let again = id == shell::ID_MOVE || (shell::ID_SHOW..shell::ID_SHOW + 100).contains(&id);
            if self.on_menu(id) {
                return true;
            }
            if !again {
                if let Some(f) = &mut self.flash {
                    f.1 = Instant::now(); // меню було відкрите - відлік підсвітки з моменту закриття
                }
                return false;
            }
            let mut st = self.menu_state();
            st.only_shows = true;
            st.pos = Some(pos);
            (id, pos) = shell::popup_menu(hwnd, &st);
        }
    }
}
