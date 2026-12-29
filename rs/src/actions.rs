// Дії по картках: значок у куті картки при наведенні відкриває сайт або програму.
// Таблиця за замовчуванням тут; у config.json "actions": {"weather": "https://...", "gauges": ["argus","taskmgr"], "light": false}.
use crate::card::Env;
use std::path::Path;

pub struct Action {
    pub glyph: &'static str,
    pub tip: String,
    pub target: String, // URL, шлях до програми або токен taskmgr/explorer
}

/// Нижній правий кут замість верхнього (щоб значок не накривав текст)
pub fn bottom_anchor(key: &str) -> bool {
    matches!(key, "weather" | "calendar" | "drives")
}

/// «×» унизу праворуч (лівіше значків дій): у цих карток у верхніх кутах стрілки ‹ ›
pub fn hide_bottom(key: &str) -> bool {
    matches!(key, "calendar" | "windows")
}

fn subst(s: &str, env: &Env) -> String {
    s.replace("{lat}", &env.cfg.f("lat", 50.4501).to_string()).replace("{lon}", &env.cfg.f("lon", 30.5234).to_string()).replace("{city}", &env.cfg.s("city", "Київ"))
}

/// Сайт ДТЕК для регіону з lightRegion (дані Baskerville42); для інших регіонів - загальна сторінка графіків
fn dtek(env: &Env) -> String {
    match crate::cards::light::region_slug(&env.cfg.s("lightRegion", "")).as_str() {
        "kyiv" => "https://www.dtek-kem.com.ua/ua/shutdowns",
        "kyiv-region" => "https://www.dtek-krem.com.ua/ua/shutdowns",
        "dnipro" | "dnipropetrovsk" => "https://www.dtek-dnem.com.ua/ua/shutdowns",
        "odesa" => "https://www.dtek-oem.com.ua/ua/shutdowns",
        "donetsk" => "https://www.dtek-donec.com.ua/ua/shutdowns",
        _ => "https://poweroff.yasno.com.ua/",
    }
    .into()
}

fn defaults(key: &str, env: &Env) -> Vec<&'static str> {
    let _ = env;
    match key {
        "weather" => vec!["https://www.windy.com/{lat}/{lon}?{lat},{lon},8"],
        "gauges" | "procs" => vec!["argus", "taskmgr"],
        "calendar" => vec!["https://calendar.google.com"],
        "battery" => vec!["ms-settings:powersleep"],
        "drives" => vec!["explorer", "diskinfo"],
        "net" => vec!["ms-settings:network-status"],
        "rates" => vec!["https://bank.gov.ua/ua/markets/exchangerates"],
        "lostfilm" => vec!["https://www.lostfilm.tv/new/"],
        "arxiv" => vec!["https://arxiv.org/list/gr-qc/new"],
        "github" => vec!["https://github.com"],
        "air" => vec!["https://www.saveecobot.com/"],
        "alert" => vec!["https://alerts.in.ua/"],
        "moon" => vec!["https://www.timeanddate.com/moon/ukraine/kyiv"],
        "space" => vec!["https://www.swpc.noaa.gov/"],
        "light" => vec!["dtek"],
        "media" => vec!["mediaapp"],
        _ => vec![],
    }
}

fn exists(p: &str) -> bool {
    Path::new(p).exists()
}

fn resolve(tok: &str, env: &Env) -> Option<Action> {
    let a = |glyph, tip: &str, target: String| Some(Action { glyph, tip: tip.into(), target });
    match tok {
        "argus" => {
            let p = env.cfg.s("argusPath", "D:\\Programs\\TotalCmd\\Utility\\Argus\\Argus.exe");
            if exists(&p) { a("\u{E9D9}", "Argus", p) } else { None }
        }
        "mediaapp" => a("\u{E8A7}", "Перейти до програми, що грає", "mediaapp".into()),
        "taskmgr" => a("\u{E8A7}", "Диспетчер завдань", "taskmgr".into()),
        "explorer" => a("\u{E8B7}", "Провідник", "explorer".into()),
        "diskinfo" => {
            let p = env.cfg.s("diskInfoPath", "D:\\Programs\\Utility\\CrystalDiskInfo\\DiskInfo64.exe");
            if exists(&p) { a("\u{EDA2}", "CrystalDiskInfo", p) } else { None }
        }
        "dtek" => a("\u{E774}", "Графіки відключень ДТЕК", dtek(env)),
        t if t.starts_with("http") || t.contains(':') || t.contains('\\') => {
            let (g, tip) = if t.starts_with("http") {
                ("\u{E774}", "Відкрити сайт")
            } else if t.starts_with("ms-settings") {
                ("\u{E713}", "Параметри Windows")
            } else {
                ("\u{E8A7}", "Відкрити")
            };
            a(g, tip, subst(t, env))
        }
        _ => None,
    }
}

fn tip_for(key: &str, glyph: &'static str, tip: String) -> String {
    match (key, glyph) {
        ("weather", _) => "Прогноз у браузері".into(),
        ("calendar", _) => "Календар".into(),
        ("battery", _) => "Живлення й сон".into(),
        ("net", _) => "Параметри мережі".into(),
        ("rates", _) => "Курси НБУ".into(),
        ("lostfilm", _) => "Новинки LostFilm".into(),
        ("arxiv", _) => "Нові статті arXiv".into(),
        ("github", _) => "GitHub".into(),
        ("air", _) => "Якість повітря".into(),
        ("alert", _) => "Карта тривог".into(),
        ("moon", _) => "Фази Місяця".into(),
        ("space", _) => "Космічна погода".into(),
        ("media", _) => "Перейти до програми, що грає".into(),
        _ => tip,
    }
}

pub fn for_card(key: &str, env: &Env) -> Vec<Action> {
    if !env.cfg.b("cardActions", true) {
        return vec![];
    }
    let toks: Vec<String> = match env.cfg.get("actions").and_then(|a| a.get(key)) {
        Some(serde_json::Value::String(s)) if !s.is_empty() => vec![s.clone()],
        Some(serde_json::Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect(),
        Some(_) => return vec![], // false / "" - без значка
        None => defaults(key, env).iter().map(|s| s.to_string()).collect(),
    };
    toks.iter().filter_map(|t| resolve(t, env)).take(2).map(|mut a| {
        a.tip = tip_for(key, a.glyph, a.tip);
        a
    }).collect()
}
