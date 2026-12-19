// Телевізор Samsung (Tizen): стан через http://<ip>:8001/api/v2/, пульт - власний WebSocket (wss://<ip>:8002), без PowerShell.
// Картка є, якщо в config.json задано tvIp; видно її, поки телевізор увімкнений. Токен доступу: tv-token.txt поруч із config.json.
use crate::card::*;
use crate::gfx::*;
use chrono::{DateTime, Local};
use serde_json::Value;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Pending {
    key: String,
    n: u32,
    deadline: Option<Instant>,
}

pub struct Tv {
    ip: String,
    script: PathBuf,
    next: Option<DateTime<Local>>,
    visible: bool,
    name: String,
    info: String,
    pend: Arc<Mutex<Pending>>,
}

/// Надсилає клавіші через wss://ip:8002/api/v2/channels/samsung.remote.control (сертифікат ТВ самопідписаний)
pub fn tv_keys(ip: &str, token_file: &PathBuf, key: &str, n: u32, delay_ms: u64) -> Result<(), String> {
    use base64::Engine;
    use std::net::{TcpStream, ToSocketAddrs};
    use tungstenite::Message;
    let token = std::fs::read_to_string(token_file).unwrap_or_default().trim().to_string();
    let name = base64::engine::general_purpose::STANDARD.encode("Desktop Widget");
    let url = format!("wss://{ip}:8002/api/v2/channels/samsung.remote.control?name={name}{}", if token.is_empty() { String::new() } else { format!("&token={token}") });
    let addr = (ip, 8002).to_socket_addrs().map_err(|e| e.to_string())?.next().ok_or("адреса")?;
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).map_err(|e| e.to_string())?;
    // перше підключення: ТВ показує «Дозволити?» і чекає на пульт, тож читаємо довго
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(40)));
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(5)));
    let tls = native_tls::TlsConnector::builder().danger_accept_invalid_certs(true).danger_accept_invalid_hostnames(true).build().map_err(|e| e.to_string())?;
    let stream = tls.connect(ip, tcp).map_err(|e| e.to_string())?;
    let (mut ws, _) = tungstenite::client(url.as_str(), stream).map_err(|e| e.to_string())?;
    let mut connected = false;
    for _ in 0..6 {
        match ws.read() {
            Ok(Message::Text(t)) => {
                if let Some(i) = t.find("\"token\"") {
                    let tok: String = t[i + 8..].chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit()).collect();
                    if !tok.is_empty() && tok != token {
                        if let Ok(mut f) = std::fs::File::create(token_file) {
                            let _ = f.write_all(tok.as_bytes());
                        }
                    }
                }
                if t.contains("ms.channel.connect") {
                    connected = true;
                    break;
                }
                if t.contains("unauthorized") || t.contains("timeOut") {
                    return Err(format!("ТВ відхилив: {t}"));
                }
            }
            Ok(_) => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    if !connected {
        return Err("немає ms.channel.connect".into());
    }
    for _ in 0..n {
        let m = format!("{{\"method\":\"ms.remote.control\",\"params\":{{\"Cmd\":\"Click\",\"DataOfCmd\":\"{key}\",\"Option\":\"false\",\"TypeOfRemote\":\"SendRemoteKey\"}}}}");
        ws.send(Message::Text(m.into())).map_err(|e| e.to_string())?;
        std::thread::sleep(Duration::from_millis(delay_ms));
    }
    let _ = ws.close(None);
    Ok(())
}

fn send(ip: &str, token_file: &PathBuf, key: &str, n: u32) {
    if key.is_empty() {
        return;
    }
    let (ip, tf, key) = (ip.to_string(), token_file.clone(), key.to_string());
    std::thread::spawn(move || {
        if let Err(e) = tv_keys(&ip, &tf, &key, n, 150) {
            eprintln!("tv: {e}");
        }
    });
}

/// токен: tv-token.txt поруч із config.json; якщо його ще немає, а є в старій папці SamsungTV - беремо звідти
pub fn token_file(root: &std::path::Path) -> PathBuf {
    let mut f = root.join("tv-token.txt");
    if !f.exists() {
        if let Some(old) = root.parent().map(|p| p.join("SamsungTV").join("tv-token.txt")).filter(|p| p.exists()) {
            f = old;
        }
    }
    f
}

pub fn build(env: &Env) -> Option<Box<dyn Card>> {
    let ip = env.cfg.s("tvIp", "");
    if ip.is_empty() {
        return None;
    }
    let script = token_file(&env.root);
    Some(Box::new(Tv { ip, script, next: None, visible: false, name: "Телевізор".into(), info: String::new(), pend: Arc::new(Mutex::new(Pending::default())) }))
}

fn html_decode(s: &str) -> String {
    s.replace("&amp;", "&").replace("&quot;", "\"").replace("&#39;", "'").replace("&lt;", "<").replace("&gt;", ">")
}

impl Card for Tv {
    fn key(&self) -> String {
        "tv".into()
    }
    fn title(&self) -> Option<String> {
        Some("Телевізор".into())
    }
    fn visible(&self) -> bool {
        self.visible
    }
    fn refresh(&mut self) {
        self.next = None;
    }
    fn tick(&mut self, env: &mut Env) {
        if self.next.map_or(true, |n| env.now >= n) {
            self.next = Some(env.now + chrono::Duration::seconds(20));
            let url = format!("http://{}:8001/api/v2/", self.ip);
            env.spawn("tv|", move || Ok(crate::card::agent_t(3).get(&url).call().ok().and_then(|r| r.into_string().ok()).unwrap_or_else(|| "OFF".into())));
        }
    }
    fn data(&mut self, _sub: &str, res: Result<String, String>, env: &mut Env) {
        let t = res.unwrap_or_default();
        let d = if t != "OFF" { serde_json::from_str::<Value>(&t).ok().map(|j| j["device"].clone()) } else { None };
        match d {
            Some(d) if d["PowerState"].as_str() == Some("on") => {
                self.name = html_decode(d["name"].as_str().unwrap_or(""));
                self.info = format!("{} · увімкнений", d["modelName"].as_str().unwrap_or(""));
                self.visible = true;
            }
            _ => {
                self.visible = false;
                self.next = Some(env.now + chrono::Duration::seconds(30));
            }
        }
    }
    fn click(&mut self, id: i32, env: &mut Env) {
        let keys = ["KEY_VOLDOWN", "KEY_VOLUP", "KEY_MUTE", "KEY_HOME", "KEY_POWER"];
        let Some(k) = keys.get((id - 1) as usize) else { return };
        let (ip, script) = (self.ip.clone(), self.script.clone());
        env.log(&format!("tv: {k}"));
        let mut p = self.pend.lock().unwrap();
        let start_thread = p.deadline.is_none();
        if p.key == *k {
            p.n += 1;
        } else {
            // інша кнопка: попередню відправляємо одразу
            let (pk, pn) = (std::mem::take(&mut p.key), p.n);
            send(&ip, &script, &pk, pn);
            p.key = k.to_string();
            p.n = 1;
        }
        p.deadline = Some(Instant::now() + Duration::from_millis(450));
        if *k == "KEY_POWER" {
            self.next = Some(env.now + chrono::Duration::seconds(6));
        }
        drop(p);
        if start_thread {
            let pend = self.pend.clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_millis(50));
                let mut p = pend.lock().unwrap();
                match p.deadline {
                    Some(d) if Instant::now() >= d => {
                        let (k, n) = (std::mem::take(&mut p.key), p.n);
                        p.n = 0;
                        p.deadline = None;
                        drop(p);
                        send(&ip, &script, &k, n);
                        break;
                    }
                    None => break,
                    _ => {}
                }
            });
        }
    }
    fn content(&mut self, cv: &mut Cv, w: f32, _env: &Env) -> f32 {
        let tn = T::new(11.0).semi().trim();
        let ti = T::new(9.5).op(0.75).trim();
        let icon = T::new(14.0).mdl();
        let bh = cv.line_h(&icon) + 6.0;
        let total = cv.line_h(&tn) + cv.line_h(&ti) + 4.0 + bh;
        if cv.dry {
            return total;
        }
        cv.text(&tn, &self.name, 0.0, 0.0, w);
        cv.text(&ti, &self.info, 0.0, cv.line_h(&tn), w);
        let yb = cv.line_h(&tn) + cv.line_h(&ti) + 4.0;
        let glyphs = ["\u{E738}", "\u{E710}", "\u{E74F}", "\u{E80F}", "\u{E7E8}"];
        let bw: Vec<f32> = glyphs.iter().map(|g| cv.width(&icon, g) + 14.0).collect();
        let mut x = (w - bw.iter().sum::<f32>()) / 2.0;
        for (i, g) in glyphs.iter().enumerate() {
            let id = i as i32 + 1;
            let hov = cv.hov(id);
            if hov {
                cv.rect(x, yb, bw[i], bh, 0.0, hex("#22FFFFFF"));
            }
            let t = icon.clone().c(if hov { "#FFFFFF" } else { "#D5DEE7" });
            cv.text(&t, g, x + 7.0, yb + (bh - cv.line_h(&t)) / 2.0, bw[i]);
            cv.hit(x, yb, bw[i], bh, id);
            x += bw[i];
        }
        total
    }
}
