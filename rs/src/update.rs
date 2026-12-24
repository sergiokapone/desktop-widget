// Оновлення з GitHub Releases: перевірка останнього релізу, завантаження zip, підміна exe (config.json не чіпаємо).
use crate::card::Env;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const NO_WINDOW: u32 = 0x0800_0000;

const REPO: &str = "sergiokapone/desktop-widget";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn parse_ver(s: &str) -> Vec<u32> {
    let t = s.trim_start_matches(|c: char| !c.is_ascii_digit());
    t.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).map(|p| p.parse().unwrap_or(0)).collect()
}

/// Прибирає exe.old після попереднього оновлення
pub fn cleanup() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(exe.with_extension("exe.old"));
    }
}

/// Потік: перевірка. Відповідь "update|check": "none" або "<версія>|<url zip>"
pub fn check(env: &Env) {
    env.spawn("update|check", query);
}

/// Тиха фонова перевірка раз на добу: відповідь "update|bg" (як у check); результат пишемо в кеш
pub fn check_bg(env: &Env) {
    let f = env.cache.join("update-last.txt");
    env.spawn("update|bg", move || {
        let r = query()?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let _ = std::fs::write(f, format!("{now}|{r}"));
        Ok(r)
    });
}

/// Кеш останньої фонової перевірки: (скільки секунд тому, відповідь "none" або "<версія>|<url>")
pub fn cached(env: &Env) -> Option<(u64, String)> {
    let s = std::fs::read_to_string(env.cache.join("update-last.txt")).ok()?;
    let (t, r) = s.trim().split_once('|')?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some((now.saturating_sub(t.parse().ok()?), r.to_string()))
}

/// Чи ця відповідь означає справді новішу версію
pub fn newer(r: &str) -> bool {
    r != "none" && r.split_once('|').map_or(false, |(v, _)| parse_ver(v) > parse_ver(VERSION))
}

/// Запасний шлях без api.github.com (його анонімний ліміт - 60 запитів на годину з IP, далі 403):
/// /releases/latest перенаправляє на /releases/tag/<тег>, а zip береться зі сторінки expanded_assets/<тег>
fn query_web() -> Result<String, String> {
    let ua = "desktop-widget-updater";
    let no_redirect = ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(20)).user_agent(ua).redirects(0).build();
    let r = no_redirect.get(&format!("https://github.com/{REPO}/releases/latest")).call().map_err(|e| e.to_string())?;
    let loc = r.header("location").ok_or("GitHub не дав перенаправлення на останній реліз")?.to_string();
    let tag = loc.rsplit("/tag/").next().filter(|t| !t.is_empty() && !t.contains('/')).ok_or("не вдалось визначити тег релізу")?.to_string();
    if parse_ver(&tag) <= parse_ver(VERSION) {
        return Ok("none".into());
    }
    let agent = ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(20)).user_agent(ua).build();
    let html = agent.get(&format!("https://github.com/{REPO}/releases/expanded_assets/{tag}")).call().map_err(|e| e.to_string())?.into_string().map_err(|e| e.to_string())?;
    let prefix = format!("/{REPO}/releases/download/");
    let href = html
        .split("href=\"")
        .skip(1)
        .filter_map(|s| s.split('"').next())
        .find(|h| h.starts_with(&prefix) && h.ends_with(".zip"))
        .ok_or("у релізі немає zip")?;
    Ok(format!("{}|https://github.com{}", tag.trim_start_matches(|c: char| !c.is_ascii_digit()), href))
}

fn query() -> Result<String, String> {
    match query_api() {
        // 403/429 = вичерпано анонімний ліміт API: пробуємо без API
        Err(e) if e.contains("status code 403") || e.contains("status code 429") => query_web().map_err(|e2| format!("{e}; запасний шлях: {e2}")),
        r => r,
    }
}

fn query_api() -> Result<String, String> {
    {
        let agent = ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(20)).user_agent("desktop-widget-updater").build();
        let body = agent.get(&format!("https://api.github.com/repos/{REPO}/releases/latest")).call().map_err(|e| e.to_string())?.into_string().map_err(|e| e.to_string())?;
        let j: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
        let tag = j["tag_name"].as_str().unwrap_or("");
        if parse_ver(tag) <= parse_ver(VERSION) {
            return Ok("none".into());
        }
        let url = j["assets"].as_array().and_then(|a| a.iter().filter_map(|x| x["browser_download_url"].as_str()).find(|u| u.ends_with(".zip"))).ok_or("у релізі немає zip")?;
        Ok(format!("{}|{}", tag.trim_start_matches(|c: char| !c.is_ascii_digit()), url))
    }
}

/// Потік: завантаження, розпакування й перевірка нового exe. Відповідь "update|ready": шлях до нього; сам віджет ще не змінено
pub fn fetch(env: &Env, url: String) {
    let cache = env.cache.clone();
    env.spawn("update|ready", move || {
        let tmp = cache.join("update");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
        let zip = tmp.join("new.zip");
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(120)).user_agent("desktop-widget-updater").build();
        let mut rd = agent.get(&url).call().map_err(|e| e.to_string())?.into_reader();
        let mut f = std::fs::File::create(&zip).map_err(|e| e.to_string())?;
        std::io::copy(&mut rd, &mut f).map_err(|e| e.to_string())?;
        drop(f);
        // bsdtar з Windows 10+ розпаковує zip
        let out = tmp.join("x");
        std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        let st = Command::new("tar").arg("-xf").arg(&zip).arg("-C").arg(&out).creation_flags(NO_WINDOW).status().map_err(|e| e.to_string())?;
        if !st.success() {
            return Err("не вдалось розпакувати zip".into());
        }
        let mut found = None;
        let mut stack = vec![out.clone()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).map_err(|e| e.to_string())?.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.file_name().map(|n| n.eq_ignore_ascii_case("desktop-widget.exe")).unwrap_or(false) {
                    found = Some(p);
                }
            }
        }
        let new = found.ok_or("у zip немає desktop-widget.exe")?;
        // новий exe має запуститись і справді бути новішим: інакше віджет не стартував би або оновлювався б по колу
        let v = probe(&new)?;
        if parse_ver(&v) <= parse_ver(VERSION) {
            return Err(format!("у zip версія {v}, а не новіша за {VERSION}"));
        }
        Ok(new.to_string_lossy().into_owned())
    });
}

/// Запускає exe з --version і повертає, що він відповів
fn probe(exe: &Path) -> Result<String, String> {
    let mut c = Command::new(exe).arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(NO_WINDOW).spawn().map_err(|e| format!("новий exe не запускається: {e}"))?;
    let t = Instant::now();
    let st = loop {
        match c.try_wait().map_err(|e| e.to_string())? {
            Some(st) => break st,
            None if t.elapsed() > Duration::from_secs(30) => {
                let _ = c.kill();
                let _ = c.wait();
                return Err("новий exe не відповів на перевірку".into());
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let mut s = String::new();
    if let Some(mut o) = c.stdout.take() {
        let _ = o.read_to_string(&mut s);
    }
    if !st.success() || parse_ver(&s).is_empty() {
        return Err(format!("новий exe не пройшов перевірку ({st})"));
    }
    Ok(s.trim().to_string())
}

/// Записи голосу з архіву кладемо поруч із config.json. Наявні не чіпаємо: користувач міг підкласти свої
fn copy_sounds(env: &Env, new: &Path) {
    let Some(rd) = new.parent().and_then(|d| std::fs::read_dir(d.join("sounds")).ok()) else { return };
    let dst = env.root.join("sounds");
    for p in rd.flatten().map(|e| e.path()).filter(|p| p.extension().map_or(false, |x| x.eq_ignore_ascii_case("wav"))) {
        let Some(to) = p.file_name().map(|n| dst.join(n)).filter(|t| !t.exists()) else { continue };
        if let Err(e) = std::fs::create_dir_all(&dst).and_then(|_| std::fs::copy(&p, &to)) {
            env.log(&format!("оновлення: {}: {e}", to.display()));
        }
    }
}

/// Підміняє exe перевіреним новим і запускає його. Якщо щось не вийшло, повертає старий exe на місце
pub fn apply(env: &Env, new: &Path) -> Result<(), String> {
    copy_sounds(env, new);
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let old = exe.with_extension("exe.old");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&exe, &old).map_err(|e| e.to_string())?; // запущений exe можна перейменувати
    let done = env.cache.join(DONE);
    let r = std::fs::copy(new, &exe).map_err(|e| e.to_string()).and_then(|_| {
        let _ = std::fs::write(&done, VERSION);
        if crate::shell::restart() { Ok(()) } else { Err("нова версія не запустилась".into()) }
    });
    if r.is_err() {
        let _ = std::fs::remove_file(&done);
        let _ = std::fs::remove_file(&exe);
        let _ = std::fs::rename(&old, &exe);
    }
    let _ = std::fs::remove_dir_all(env.cache.join("update"));
    r
}

const DONE: &str = "update-done.txt";

/// Перший старт після оновлення: true один раз
pub fn just_updated(env: &Env) -> bool {
    let f = env.cache.join(DONE);
    let r = std::fs::read_to_string(&f).map_or(false, |v| parse_ver(&v) < parse_ver(VERSION));
    let _ = std::fs::remove_file(f);
    r
}
