//! Оновлення програми й відповіді фонових потоків.

use super::*;

impl App {
    /// Тиха перевірка оновлень: за 15 с після старту й далі раз на добу (checkUpdates:false вимикає); без жодних вікон.
    /// З autoUpdate нова версія ще й сама завантажується і встановлюється, коли віджетом ніхто не користується
    pub(crate) fn update_poll(&mut self) {
        let auto = self.env.cfg.b("autoUpdate", false);
        if auto && self.env.tick >= 15 {
            self.auto_update();
        }
        if self.env.tick < 15 || !(auto || self.env.cfg.b("checkUpdates", true)) || self.upd_next.map_or(false, |t| Instant::now() < t) {
            return;
        }
        match update::cached(&self.env) {
            Some((age, r)) if age < 86400 => {
                self.upd_next = Some(Instant::now() + std::time::Duration::from_secs(86400 - age));
                self.set_update(&r);
            }
            _ => {
                self.upd_next = Some(Instant::now() + std::time::Duration::from_secs(86400));
                update::check_bg(&self.env);
            }
        }
    }

    pub(crate) fn auto_update(&mut self) {
        let Some((v, u)) = self.upd.clone() else { return };
        if self.upd_ready.as_ref().map_or(false, |r| r.0 == v) {
            if self.quiet() {
                self.apply_update();
            }
        } else if self.upd_job.is_none() && self.upd_retry.map_or(true, |t| Instant::now() >= t) {
            self.env.log(&format!("автооновлення: завантажую {v}"));
            self.upd_job = Some(v);
            update::fetch(&self.env, u);
        }
    }

    /// Перезапуск зараз нікому не завадить: курсор не на віджеті, нічого не тягнуть, не записують, таймер не йде
    pub(crate) fn quiet(&self) -> bool {
        !self.edit && self.drag.is_none() && self.cdrag.is_none() && self.slider_drag.is_none() && self.peek.is_none() && self.undo.is_none() && shell::top_menu().is_none() && !self.over_widget() && !self.cards.iter().any(|c| c.hold())
    }

    /// Користувач попросив оновитись: завантажити (якщо ще ні) і встановити відразу
    pub(crate) fn update_now(&mut self, v: String, u: String) {
        if self.upd_ready.as_ref().map_or(false, |r| r.0 == v) {
            self.apply_update();
            return;
        }
        self.env.toast.push(("Оновлення віджета".into(), format!("Завантажую {v}…")));
        self.upd_now = true;
        if self.upd_job.is_none() {
            self.upd_job = Some(v);
            update::fetch(&self.env, u);
        }
    }

    pub(crate) fn apply_update(&mut self) {
        if self.bye {
            return;
        }
        let Some((v, p)) = self.upd_ready.take() else { return };
        match update::apply(&self.env, std::path::Path::new(&p)) {
            Ok(()) => {
                self.env.log(&format!("оновлено до {v}, перезапуск"));
                self.upd = None;
                self.bye = true;
                unsafe { PostQuitMessage(0) };
            }
            Err(e) => self.update_failed(e),
        }
    }

    /// Ручне оновлення каже про помилку вголос, автоматичне - лише в журнал і пробує знову за 6 годин
    pub(crate) fn update_failed(&mut self, e: String) {
        self.upd_retry = Some(Instant::now() + std::time::Duration::from_secs(6 * 3600));
        if std::mem::take(&mut self.upd_now) {
            self.env.toast.push(("Оновлення віджета".into(), format!("Не вдалось: {e}")));
        } else {
            self.env.log(&format!("автооновлення не вдалось: {e}"));
        }
    }

    pub(crate) fn set_update(&mut self, r: &str) {
        let new = if update::newer(r) {
            let (v, u) = r.split_once('|').unwrap_or((r, ""));
            (self.env.cfg.s("skipUpdate", "") != v).then(|| (v.to_string(), u.to_string()))
        } else {
            None
        };
        if new != self.upd {
            self.upd = new;
            self.render();
        }
    }

    pub(crate) fn on_update(&mut self, sub: &str, res: Result<String, String>) {
        match (sub, res) {
            ("bg", Ok(r)) => self.set_update(&r),
            ("bg", Err(e)) => self.env.log(&format!("update bg: {e}")),
            ("check", Ok(r)) if !update::newer(&r) => {
                self.say(&format!("У вас остання версія ({}).", update::VERSION), MB_OK | MB_ICONINFORMATION);
            }
            ("check", Ok(r)) => {
                let (ver, url) = r.split_once('|').unwrap_or((&r, ""));
                let q = format!("Доступна версія {ver} (у вас {}).\nЗавантажити й встановити? Віджет перезапуститься.", update::VERSION);
                if self.say(&q, MB_YESNO | MB_ICONQUESTION).0 == 6 {
                    self.update_now(ver.to_string(), url.to_string());
                }
            }
            ("ready", Ok(p)) => {
                if let Some(v) = self.upd_job.take() {
                    self.upd_ready = Some((v, p));
                    if self.upd_now {
                        self.apply_update();
                    }
                }
            }
            ("ready", Err(e)) => {
                self.upd_job = None;
                self.update_failed(e);
            }
            ("check", Err(e)) => {
                self.say(&format!("Не вдалося перевірити оновлення:\n{e}"), MB_OK | MB_ICONWARNING);
            }
            _ => {}
        }
    }
}
