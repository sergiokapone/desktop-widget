// Конфіг: той самий config.json, що й у PowerShell-версії (читаємо, не пишемо), із такими ж типовими значеннями.
use serde_json::Value;
use std::path::{Path, PathBuf};

pub struct Cfg {
    pub v: Value,
    pub path: PathBuf,
}

impl Cfg {
    pub fn load(path: &Path) -> Cfg {
        let v = std::fs::read(path)
            .ok()
            .and_then(|b| {
                let s = String::from_utf8_lossy(&b).trim_start_matches('\u{feff}').to_string();
                serde_json::from_str::<Value>(&s).ok()
            })
            .unwrap_or(Value::Object(Default::default()));
        Cfg { v, path: path.to_path_buf() }
    }
    pub fn get(&self, k: &str) -> Option<&Value> {
        self.v.get(k).filter(|x| !x.is_null())
    }
    pub fn s(&self, k: &str, d: &str) -> String {
        match self.get(k) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            Some(Value::Bool(b)) => b.to_string(),
            _ => d.to_string(),
        }
    }
    pub fn f(&self, k: &str, d: f64) -> f64 {
        match self.get(k) {
            Some(Value::Number(n)) => n.as_f64().unwrap_or(d),
            Some(Value::String(s)) => s.parse().unwrap_or(d),
            _ => d,
        }
    }
    pub fn i(&self, k: &str, d: i64) -> i64 {
        self.f(k, d as f64) as i64
    }
    pub fn b(&self, k: &str, d: bool) -> bool {
        match self.get(k) {
            Some(Value::Bool(b)) => *b,
            Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0) != 0.0,
            _ => d,
        }
    }
    pub fn arr(&self, k: &str) -> Vec<Value> {
        match self.get(k) {
            Some(Value::Array(a)) => a.clone(),
            Some(Value::String(s)) => vec![Value::String(s.clone())],
            _ => vec![],
        }
    }
    pub fn strs(&self, k: &str) -> Vec<String> {
        self.arr(k).iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()
    }
    /// show.<name>: відсутній ключ = показувати
    pub fn show(&self, name: &str) -> bool {
        match self.v.get("show").and_then(|s| s.get(name)) {
            Some(Value::Bool(b)) => *b,
            Some(Value::Number(n)) => n.as_f64().unwrap_or(1.0) != 0.0,
            _ => true,
        }
    }
    pub fn width(&self) -> f32 {
        self.f("width", 150.0) as f32
    }
    pub fn placement(&self, side: &str) -> Vec<String> {
        self.v
            .get("placement")
            .and_then(|p| p.get(side))
            .and_then(|a| a.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
            .unwrap_or_default()
    }
}

pub fn find_config(arg: Option<String>) -> PathBuf {
    if let Some(a) = arg {
        return PathBuf::from(a);
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let mut cands: Vec<PathBuf> = Vec::new();
    let mut d = exe.parent().map(|p| p.to_path_buf());
    for _ in 0..4 {
        if let Some(dir) = &d {
            cands.push(dir.join("config.json"));
            cands.push(dir.join("DesktopWidget").join("config.json"));
            d = dir.parent().map(|p| p.to_path_buf());
        }
    }
    // прототип лежить поруч зі старим віджетом
    cands.push(PathBuf::from(r"D:\Programs\Utility\DesktopWidget\config.json"));
    if let Some(p) = cands.iter().find(|p| p.exists()) {
        return p.clone();
    }
    // перший запуск з розповсюдженого пакета: config.json ще немає - створюємо з config.example.json поруч з exe
    if let Some(dir) = exe.parent() {
        let (ex, cf) = (dir.join("config.example.json"), dir.join("config.json"));
        if ex.exists() && std::fs::copy(&ex, &cf).is_ok() {
            return cf;
        }
    }
    PathBuf::from("config.json")
}
