// GitHub: непрочитані сповіщення й стан останніх збірок (GitHub Actions). Клік по рядку відкриває сторінку.
// Картка типово вимкнена (меню > Віджети) і, поки вимкнена, нічого не запитує.
// Вхід: "githubToken" у config.json або токен від GitHub CLI («gh auth login»); він лишається тільки в пам'яті.
// config.json: "githubRepos": ["власник/репо"] (порожньо - ваші нещодавно оновлені), "githubMax" (4), "githubMinutes" (5), "githubToast" (true).
use crate::card::*;
use crate::gfx::*;
use chrono::{DateTime, Local};
use serde_json::Value;
use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Debug)]
enum St {
    Ok,
    Run,
    Fail,
    Other, // скасовано чи пропущено
}

#[derive(Clone, Debug)]
struct Build {
    repo: String,
    name: String,
    st: St,
    id: i64,
    at: Option<DateTime<Local>>,
    url: String,
}

pub struct Github {
    next: Option<DateTime<Local>>,
    busy: bool,
    token: Arc<Mutex<Option<String>>>, // від gh; щоб не запускати gh щоразу
    notes: Option<usize>,              // None - токен не дає доступу до сповіщень
    builds: Vec<Build>,
    failed: HashMap<String, i64>, // репозиторій -> невдала збірка, про яку вже сказали
    loaded: bool,
    msg: String,
}

impl Github {
    pub fn new() -> Github {
        Github { next: None, busy: false, token: Arc::new(Mutex::new(None)), notes: None, builds: vec![], failed: HashMap::new(), loaded: false, msg: "Завантажую…".into() }
    }
}

const NO_LOGIN: &str = "Немає входу: виконайте gh auth login або додайте githubToken";

fn gh_token(path: &str) -> Option<String> {
    let mut v = vec![path.to_string()];
    v.push("gh.exe".into());
    v.push(format!("{}\\GitHub CLI\\gh.exe", std::env::var("ProgramFiles").unwrap_or_default()));
    v.into_iter().filter(|p| !p.is_empty()).find_map(|p| {
        let o = std::process::Command::new(p).args(["auth", "token", "--hostname", "github.com"]).stdin(std::process::Stdio::null()).creation_flags(0x0800_0000).output().ok()?;
        let t = String::from_utf8_lossy(&o.stdout).trim().to_string();
        (o.status.success() && !t.is_empty()).then_some(t)
    })
}

fn get(ag: &ureq::Agent, tok: &str, path: &str) -> Result<Value, String> {
    let r = ag.get(&format!("https://api.github.com/{path}")).set("Accept", "application/vnd.github+json").set("Authorization", &format!("Bearer {tok}")).call().map_err(|e| match e {
        ureq::Error::Status(c, _) => format!("HTTP {c}"),
        e => e.to_string(),
    })?;
    serde_json::from_str(&r.into_string().map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

/// Стан репозиторію: беремо останню збірку кожного сценарію (workflow) і показуємо найважливішу: іде > впала > решта
fn summary(repo: &str, runs: &Value) -> Option<Build> {
    let mut seen = Vec::new();
    let mut best: Option<Build> = None;
    for r in runs["workflow_runs"].as_array()? {
        let wf = r["workflow_id"].as_i64().unwrap_or(0);
        if seen.contains(&wf) {
            continue;
        }
        seen.push(wf);
        let st = match (r["status"].as_str().unwrap_or(""), r["conclusion"].as_str().unwrap_or("")) {
            ("completed", "success") => St::Ok,
            ("completed", "failure" | "timed_out" | "startup_failure") => St::Fail,
            ("completed", _) => St::Other,
            _ => St::Run,
        };
        let rank = |s: St| match s {
            St::Run => 3,
            St::Fail => 2,
            St::Ok => 1,
            St::Other => 0,
        };
        if best.as_ref().map_or(true, |b| rank(st) > rank(b.st)) {
            best = Some(Build {
                repo: repo.into(),
                name: r["name"].as_str().unwrap_or("").into(),
                st,
                id: r["id"].as_i64().unwrap_or(0),
                at: r["updated_at"].as_str().and_then(|t| DateTime::parse_from_rfc3339(t).ok()).map(|t| t.with_timezone(&Local)),
                url: r["html_url"].as_str().unwrap_or("").into(),
            });
        }
    }
    best
}

/// Відповідь: {"notes": число|null, "runs": [{"repo", "runs"}]}
fn load(cfg_tok: String, gh: String, cache: &Mutex<Option<String>>, repos: Vec<String>, max: usize) -> Result<String, String> {
    let saved = cache.lock().ok().and_then(|c| c.clone());
    let tok = if !cfg_tok.is_empty() { cfg_tok } else { saved.or_else(|| gh_token(&gh)).ok_or("login")? };
    if let Ok(mut c) = cache.lock() {
        *c = Some(tok.clone());
    }
    let ag = agent();
    let notes = match get(&ag, &tok, "notifications?per_page=50") {
        Ok(v) => v.as_array().map(|a| a.len()),
        Err(e) if e == "HTTP 401" => {
            // токен відкликали або змінили: наступного разу питаємо gh знову
            if let Ok(mut c) = cache.lock() {
                *c = None;
            }
            return Err("login".into());
        }
        Err(e) if e == "HTTP 403" || e == "HTTP 404" => None, // токен без права на сповіщення
        Err(e) => return Err(e),
    };
    let auto = repos.is_empty();
    let list = if auto {
        let v = get(&ag, &tok, "user/repos?sort=pushed&affiliation=owner&per_page=12")?;
        v.as_array().map(|a| a.iter().filter_map(|r| r["full_name"].as_str().map(|s| s.to_string())).collect()).unwrap_or_default()
    } else {
        repos
    };
    let mut runs = Vec::new();
    for r in &list {
        if runs.len() >= max {
            break;
        }
        match get(&ag, &tok, &format!("repos/{r}/actions/runs?per_page=15")) {
            Ok(v) if v["workflow_runs"].as_array().map_or(false, |a| !a.is_empty()) => runs.push(serde_json::json!({ "repo": r, "runs": v })),
            Ok(_) => {}
            Err(e) if e.starts_with("HTTP 4") => {} // репозиторію немає або Actions вимкнено
            Err(e) => return Err(e),
        }
    }
    Ok(serde_json::json!({ "notes": notes, "runs": runs }).to_string())
}

/// «щойно», «12 хв», «3 год», «5 дн»
fn ago(now: DateTime<Local>, at: DateTime<Local>) -> String {
    match (now - at).num_minutes() {
        m if m < 1 => "щойно".into(),
        m if m < 60 => format!("{m} хв"),
        m if m < 1440 => format!("{} год", m / 60),
        m => format!("{} дн", m / 1440),
    }
}

impl Card for Github {
    fn key(&self) -> String {
        "github".into()
    }
    fn title(&self) -> Option<String> {
        Some("GitHub".into())
    }
    fn refresh(&mut self) {
        self.next = None;
    }
    fn tick(&mut self, env: &mut Env) {
        if self.busy || !env.cfg.show("github") || self.next.map_or(false, |n| env.now < n) {
            return;
        }
        self.busy = true;
        let (tok, gh, cache) = (env.cfg.s("githubToken", ""), env.cfg.s("ghPath", ""), self.token.clone());
        let (repos, max) = (env.cfg.strs("githubRepos"), env.cfg.i("githubMax", 4).clamp(1, 10) as usize);
        env.spawn("github|", move || load(tok, gh, &cache, repos, max));
    }
    fn data(&mut self, _sub: &str, res: Result<String, String>, env: &mut Env) {
        self.busy = false;
        let mins = env.cfg.i("githubMinutes", 5).max(2);
        self.next = Some(env.now + chrono::Duration::minutes(mins));
        let j = match res.and_then(|t| serde_json::from_str::<Value>(&t).map_err(|e| e.to_string())) {
            Ok(j) => j,
            Err(e) => {
                if e == "login" {
                    self.msg = NO_LOGIN.into();
                    self.builds.clear();
                    self.notes = None;
                    self.loaded = false;
                } else {
                    env.log(&format!("github: {e}"));
                    if !self.loaded {
                        self.msg = "Немає зв'язку з GitHub".into();
                    }
                }
                return;
            }
        };
        self.notes = j["notes"].as_u64().map(|n| n as usize);
        self.builds = j["runs"].as_array().map(|a| a.iter().filter_map(|r| summary(r["repo"].as_str()?, &r["runs"])).collect()).unwrap_or_default();
        for b in &self.builds {
            let new = b.st == St::Fail && self.failed.insert(b.repo.clone(), b.id) != Some(b.id);
            // після старту мовчимо: про старі невдачі ви вже знаєте
            if new && self.loaded && env.cfg.b("githubToast", true) {
                env.toast.push((format!("Збірка не вдалась: {}", b.repo), b.name.clone()));
            }
        }
        self.loaded = true;
        if self.builds.iter().any(|b| b.st == St::Run) {
            self.next = Some(env.now + chrono::Duration::minutes(1)); // щось збирається: дивимось частіше
        }
    }
    fn click(&mut self, id: i32, _env: &mut Env) {
        if id == 0 {
            crate::shell::open_target("https://github.com/notifications");
        } else if let Some(b) = self.builds.get(id as usize - 1).filter(|b| b.url.starts_with("https://github.com/")) {
            crate::shell::open_target(&b.url);
        }
    }
    fn content(&mut self, cv: &mut Cv, w: f32, env: &Env) -> f32 {
        let t = T::new(10.0).trim();
        let dim = T::new(9.0).c("#8FA3B5");
        if !self.loaded {
            let m = T::new(9.5).c("#8FA3B5").wrap();
            let h = cv.measure(&m, &self.msg, w).1;
            if !cv.dry {
                cv.text(&m, &self.msg, 0.0, 0.0, w);
            }
            return h;
        }
        let row = cv.line_h(&t) + 3.0;
        let mut y = 0.0;
        if let Some(n) = self.notes {
            if !cv.dry {
                let hov = cv.hov(0);
                let s = match n {
                    0 => "Сповіщень немає".to_string(),
                    50.. => "Сповіщень: 50+".to_string(),
                    n => format!("Сповіщень: {n}"),
                };
                let c = if hov { "#FFFFFF" } else if n > 0 { WARN } else { "#8FA3B5" };
                let st = if n > 0 { t.clone().semi() } else { t.clone() };
                cv.text(&st.c(c), &s, 0.0, y, w);
                cv.hit(0.0, y, w, row, 0);
            }
            y += row;
        }
        if self.builds.is_empty() {
            if !cv.dry {
                cv.text(&dim, "Збірок немає", 0.0, y, w);
            }
            y += row;
        }
        for (i, b) in self.builds.iter().enumerate() {
            if !cv.dry {
                let id = i as i32 + 1;
                let when = if b.st == St::Run { "іде…".to_string() } else { b.at.map(|a| ago(env.now, a)).unwrap_or_default() };
                let ww = cv.width(&dim, &when);
                let col = match b.st {
                    St::Ok => OK,
                    St::Run => "#47A8FF",
                    St::Fail => BAD,
                    St::Other => "#7E91A5",
                };
                cv.circle(3.5, y + cv.line_h(&t) / 2.0, 3.5, hex(col));
                let name = b.repo.rsplit('/').next().unwrap_or(&b.repo);
                let nc = if cv.hov(id) { "#FFFFFF" } else { "#D5DEE7" };
                cv.text(&t.clone().c(nc), name, 11.0, y, (w - 11.0 - ww - 5.0).max(10.0));
                cv.text(&dim, &when, w - ww, y + (cv.line_h(&t) - cv.line_h(&dim)) / 2.0, ww + 1.0);
                cv.hit(0.0, y, w, row, id);
            }
            y += row;
        }
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(wf: i64, id: i64, status: &str, concl: Value) -> Value {
        json!({ "workflow_id": wf, "id": id, "name": "w", "status": status, "conclusion": concl, "updated_at": "2026-12-20T10:00:00Z", "html_url": "https://github.com/a/b" })
    }

    #[test]
    fn worst_of_latest_runs() {
        let s = |v: Vec<Value>| summary("a/b", &json!({ "workflow_runs": v })).map(|b| (b.st, b.id));
        // впала й полагоджена: дивимось лише на останню збірку сценарію
        assert_eq!(s(vec![run(1, 9, "completed", json!("success")), run(1, 8, "completed", json!("failure"))]), Some((St::Ok, 9)));
        assert_eq!(s(vec![run(1, 9, "completed", json!("success")), run(2, 8, "completed", json!("failure"))]), Some((St::Fail, 8)));
        assert_eq!(s(vec![run(2, 8, "completed", json!("failure")), run(1, 9, "queued", Value::Null)]), Some((St::Run, 9)));
        assert_eq!(s(vec![run(1, 7, "completed", json!("cancelled"))]), Some((St::Other, 7)));
        assert_eq!(s(vec![]), None);
    }
}
