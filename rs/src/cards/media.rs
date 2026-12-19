// Зараз грає: системна медіапанель Windows (через media-helper.ps1 у Windows PowerShell 5.1) і AIMP (власний Remote API)
use crate::card::*;
use crate::gfx::*;
use base64::Engine;
use chrono::{DateTime, Local};
use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use tiny_skia as sk;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Memory::*;
use windows::Win32::UI::WindowsAndMessaging::*;

// ---------------------------------------------------------------- AIMP Remote API
const WM_AIMP_COMMAND: u32 = 0x400 + 0x75;
const WM_AIMP_PROPERTY: u32 = 0x400 + 0x77;

fn aimp_wnd() -> Option<HWND> {
    unsafe { FindWindowW(w!("AIMP2_RemoteInfo"), w!("AIMP2_RemoteInfo")).ok() }
}
fn aimp_prop(p: usize) -> i32 {
    let Some(h) = aimp_wnd() else { return -1 };
    let mut r = 0usize;
    unsafe {
        if SendMessageTimeoutW(h, WM_AIMP_PROPERTY, WPARAM(p), LPARAM(0), SMTO_ABORTIFHUNG, 300, Some(&mut r)).0 == 0 {
            return -1;
        }
    }
    r as i32
}
fn aimp_cmd(c: usize) {
    if let Some(h) = aimp_wnd() {
        unsafe {
            let _ = PostMessageW(Some(h), WM_AIMP_COMMAND, WPARAM(c), LPARAM(0));
        }
    }
}
/// [альбом, виконавець, дата, файл, жанр, назва, тривалість мс]
fn aimp_info() -> Option<[String; 7]> {
    unsafe {
        let h = OpenFileMappingW(FILE_MAP_READ.0, false, w!("AIMP2_RemoteInfo")).ok()?;
        let v = MapViewOfFile(h, FILE_MAP_READ, 0, 0, 2048);
        if v.Value.is_null() {
            let _ = CloseHandle(h);
            return None;
        }
        let b = std::slice::from_raw_parts(v.Value as *const u8, 2048);
        let i32at = |o: usize| i32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        let mut res: [String; 7] = Default::default();
        let mut ok = i32at(4) != 0;
        if ok {
            let dur = i32at(16);
            let mut pos = 88usize;
            for i in 0..6 {
                let n = i32at(40 + 4 * i);
                if n < 0 || pos + 2 * n as usize > 2048 {
                    ok = false;
                    break;
                }
                let u: Vec<u16> = (0..n as usize).map(|k| u16::from_le_bytes([b[pos + 2 * k], b[pos + 2 * k + 1]])).collect();
                res[i] = String::from_utf16_lossy(&u);
                pos += 2 * n as usize;
            }
            res[6] = dur.to_string();
        }
        let _ = UnmapViewOfFile(v);
        let _ = CloseHandle(h);
        if ok {
            Some(res)
        } else {
            None
        }
    }
}

fn hms(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn app_label(a: &str) -> String {
    let a = a.rsplit('!').next().unwrap_or(a);
    let a = a.strip_suffix(".exe").unwrap_or(a);
    let a = a.rsplit('.').next().unwrap_or(a);
    let l = a.to_lowercase();
    if l == "chrome" {
        "Chrome".into()
    } else if l == "msedge" {
        "Edge".into()
    } else if l == "firefox" {
        "Firefox".into()
    } else if l.starts_with("spotify") {
        "Spotify".into()
    } else if l.starts_with("aimp") {
        "AIMP".into()
    } else {
        cap(a)
    }
}

fn decode_img(bytes: &[u8]) -> Option<sk::Pixmap> {
    if bytes.starts_with(&[0xFF, 0xD8]) {
        jpeg_to_pixmap(bytes)
    } else {
        sk::Pixmap::decode_png(bytes).ok()
    }
}

#[derive(Default, Clone)]
struct Smtc {
    on: bool,
    app: String,
    title: String,
    artist: String,
    playing: bool,
    next: bool,
    prev: bool,
}

pub struct Media {
    helper: Option<Child>,
    start_at: DateTime<Local>,
    cmd_file: PathBuf,
    smtc: Option<Smtc>,
    smtc_art: Option<(String, sk::Pixmap)>,
    src: &'static str, // "", "aimp", "smtc"
    key: String,
    art: Option<sk::Pixmap>,
    cover_dir: Option<String>,
    // що показувати
    visible: bool,
    head: String,
    title: String,
    artist: String,
    app: String,
    pos: Option<f32>,
    playing: bool,
    prev_on: bool,
    next_on: bool,
}

impl Media {
    pub fn new() -> Media {
        Media {
            helper: None,
            start_at: Local::now(),
            cmd_file: std::env::temp_dir().join(format!("dw-media-cmd-{}.txt", std::process::id())),
            smtc: None,
            smtc_art: None,
            src: "",
            key: String::new(),
            art: None,
            cover_dir: None,
            visible: false,
            head: "Зараз грає".into(),
            title: String::new(),
            artist: String::new(),
            app: String::new(),
            pos: None,
            playing: false,
            prev_on: true,
            next_on: true,
        }
    }
    fn stop_helper(&mut self) {
        if let Some(mut c) = self.helper.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::fs::remove_file(&self.cmd_file);
    }
    fn start_helper(&mut self, env: &Env) {
        self.start_at = env.now + chrono::Duration::seconds(30);
        let hp = env.root.join("media-helper.ps1");
        if !hp.exists() {
            return;
        }
        let ps = PathBuf::from(std::env::var("SystemRoot").unwrap_or("C:\\Windows".into())).join("System32\\WindowsPowerShell\\v1.0\\powershell.exe");
        let child = Command::new(ps)
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&hp)
            .args(["-ParentPid", &std::process::id().to_string(), "-CmdFile"])
            .arg(&self.cmd_file)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000)
            .spawn();
        match child {
            Ok(mut c) => {
                if let Some(out) = c.stdout.take() {
                    let (tx, wake) = (env.tx.clone(), env.wake);
                    std::thread::spawn(move || {
                        for line in BufReader::new(out).lines().map_while(Result::ok) {
                            let _ = tx.send(Msg { key: "media|line".into(), res: Ok(line), bin: vec![] });
                            crate::wake(wake);
                        }
                    });
                }
                self.helper = Some(c);
            }
            Err(e) => env.log(&format!("media helper: {e}")),
        }
    }
    fn send(&mut self, c: &str, env: &Env) {
        if self.src == "aimp" {
            aimp_cmd(match c {
                "toggle" => 14,
                "next" => 17,
                _ => 18,
            });
            return;
        }
        if let Err(e) = std::fs::write(&self.cmd_file, c) {
            env.log(&format!("media cmd: {e}"));
        }
    }
    fn set_cover_dir(&mut self, dir: &str) {
        if self.cover_dir.as_deref() == Some(dir) {
            return;
        }
        self.cover_dir = Some(dir.to_string());
        self.art = None;
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_lowercase();
            let stem_ok = ["cover", "folder", "front", "album"].iter().any(|s| n == format!("{s}.jpg") || n == format!("{s}.jpeg") || n == format!("{s}.png"));
            if stem_ok {
                if let Ok(b) = std::fs::read(e.path()) {
                    self.art = decode_img(&b);
                }
                break;
            }
        }
    }

    /// що показати: системна медіапанель, якщо там щось грає; інакше AIMP (грає або на паузі); інакше те, що на паузі в панелі
    fn show(&mut self) {
        let o = self.smtc.clone().unwrap_or_default();
        let smtc_on = o.on && !o.title.is_empty();
        let smtc_play = smtc_on && o.playing;
        let st = aimp_prop(0x40);
        if !smtc_play && st >= 1 {
            if let Some(ai) = aimp_info() {
                self.src = "aimp";
                let title = if !ai[5].is_empty() { ai[5].clone() } else { std::path::Path::new(&ai[3]).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default() };
                let k = format!("aimp|{title}");
                if k != self.key {
                    self.key = k;
                    self.cover_dir = Some("?".into());
                }
                let dir = std::path::Path::new(&ai[3]).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
                self.set_cover_dir(&dir);
                self.title = title;
                self.artist = ai[1].clone();
                let dur: i64 = ai[6].parse().unwrap_or(0);
                let pos = aimp_prop(0x20) as i64;
                if dur > 0 && pos >= 0 {
                    self.pos = Some((pos as f32 / dur as f32).min(1.0));
                    self.app = format!("AIMP · {} / {}", hms(pos), hms(dur));
                } else {
                    self.pos = None;
                    self.app = "AIMP".into();
                }
                self.playing = st == 2;
                self.prev_on = true;
                self.next_on = true;
                self.head = if st == 2 { "Зараз грає" } else { "На паузі" }.into();
                self.visible = true;
                return;
            }
        }
        if !smtc_on {
            self.src = "";
            self.visible = false;
            return;
        }
        self.src = "smtc";
        let k = format!("{}|{}|{}", o.app, o.title, o.artist);
        if k != self.key {
            self.key = k.clone();
            self.cover_dir = None;
        }
        self.art = match &self.smtc_art {
            Some((ak, p)) if *ak == k => Some(p.clone()),
            _ => None,
        };
        self.title = o.title.clone();
        self.artist = o.artist.clone();
        self.app = app_label(&o.app);
        self.pos = None;
        self.playing = o.playing;
        self.prev_on = o.prev;
        self.next_on = o.next;
        self.head = if o.playing { "Зараз грає" } else { "На паузі" }.into();
        self.visible = true;
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        self.stop_helper();
    }
}

impl Card for Media {
    fn key(&self) -> String {
        "media".into()
    }
    fn title(&self) -> Option<String> {
        Some(self.head.clone())
    }
    fn visible(&self) -> bool {
        self.visible
    }
    fn tick(&mut self, env: &mut Env) {
        if !env.cfg.show("media") {
            self.stop_helper();
            return;
        }
        let dead = match &mut self.helper {
            Some(c) => c.try_wait().map(|s| s.is_some()).unwrap_or(true),
            None => true,
        };
        if dead {
            self.helper = None;
            if env.now >= self.start_at {
                self.start_helper(env);
            }
        }
        self.show();
    }
    fn data(&mut self, _sub: &str, res: Result<String, String>, env: &mut Env) {
        let Ok(ln) = res else { return };
        if ln.starts_with("{\"art\"") {
            if let Ok(j) = serde_json::from_str::<Value>(&ln) {
                if let (Some(a), Some(k)) = (j["art"].as_str(), j["key"].as_str()) {
                    if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(a) {
                        if let Some(p) = decode_img(&bytes) {
                            self.smtc_art = Some((k.to_string(), p));
                        }
                    }
                }
            }
        } else if let Ok(j) = serde_json::from_str::<Value>(&ln) {
            if let Some(e) = j["error"].as_str() {
                env.log(&format!("media: {e}"));
            } else {
                self.smtc = Some(Smtc {
                    on: j["on"].as_bool().unwrap_or(false),
                    app: j["app"].as_str().unwrap_or("").into(),
                    title: j["title"].as_str().unwrap_or("").into(),
                    artist: j["artist"].as_str().unwrap_or("").into(),
                    playing: j["playing"].as_bool().unwrap_or(false),
                    next: j["next"].as_bool().unwrap_or(false),
                    prev: j["prev"].as_bool().unwrap_or(false),
                });
            }
        }
        self.show();
    }
    fn click(&mut self, id: i32, env: &mut Env) {
        match id {
            1 => self.send("prev", env),
            2 => {
                self.send("toggle", env);
                self.playing = !self.playing;
            }
            3 => self.send("next", env),
            _ => {}
        }
    }
    fn content(&mut self, cv: &mut Cv, w: f32, _env: &Env) -> f32 {
        let tt = T::new(11.0).semi().wrap();
        let ta = T::new(9.5).op(0.85).trim();
        let tp = T::new(9.0).op(0.55).trim();
        let art_w = if self.art.is_some() { 52.0 } else { 0.0 };
        let tw = w - art_w;
        let lh = 14.5f32;
        // назва: рівно 2 рядки максимум (BlockLineHeight 14,5), хвіст - трикрапка
        let mut title = self.title.clone();
        let nat = cv.line_h(&tt);
        let mut lines = ((cv.measure(&tt, &title, tw).1 / nat).round() as i32).max(1);
        if lines > 2 {
            while !title.is_empty() && ((cv.measure(&tt, &format!("{title}…"), tw).1 / nat).round() as i32) > 2 {
                let cut = title.char_indices().last().map(|x| x.0).unwrap_or(0);
                title.truncate(cut);
            }
            title = format!("{}…", title.trim_end());
            lines = 2;
        }
        let th = lines as f32 * lh;
        let ah = if self.artist.is_empty() { 0.0 } else { cv.line_h(&ta) };
        let ph = cv.line_h(&tp);
        let txt_h = th + ah + ph;
        let top_h = txt_h.max(if self.art.is_some() { 44.0 } else { 0.0 });
        let pos_h = if self.pos.is_some() { 6.0 + 3.0 } else { 0.0 };
        let icon_s = T::new(14.0).mdl();
        let icon_p = T::new(16.0).mdl();
        let bh = cv.line_h(&icon_p) + 6.0;
        let total = top_h + pos_h + 4.0 + bh;
        if cv.dry {
            return total;
        }
        if let Some(a) = &self.art {
            cv.image(a, 0.0, 0.0, 44.0, 44.0, 5.0);
        }
        let ty = (top_h - txt_h) / 2.0;
        cv.text(&tt, &title, art_w, ty, tw);
        if ah > 0.0 {
            cv.text(&ta, &self.artist, art_w, ty + th, tw);
        }
        cv.text(&tp, &self.app, art_w, ty + th + ah, tw);
        if let Some(f) = self.pos {
            let y = top_h + 6.0;
            cv.rect(0.0, y, w, 3.0, 1.5, hex("#33FFFFFF"));
            cv.rect(0.0, y, (w * f).max(1.0), 3.0, 1.5, hex("#3FA7FF"));
        }
        let yb = top_h + pos_h + 4.0;
        let play = if self.playing { "\u{E769}" } else { "\u{E768}" };
        let btns: [(&str, &T, i32, bool); 3] = [("\u{E892}", &icon_s, 1, self.prev_on), (play, &icon_p, 2, true), ("\u{E893}", &icon_s, 3, self.next_on)];
        let bw: Vec<f32> = btns.iter().map(|(g, t, _, _)| cv.width(t, g) + 14.0).collect();
        let mut x = (w - bw.iter().sum::<f32>()) / 2.0;
        for (i, (g, t, id, on)) in btns.iter().enumerate() {
            let hov = cv.hov(*id);
            if hov {
                cv.rect(x, yb, bw[i], bh, 0.0, hex("#22FFFFFF"));
            }
            let mut tt2 = (*t).clone().c(if hov { "#FFFFFF" } else { "#D5DEE7" });
            if !on {
                tt2 = tt2.op(0.3);
            }
            cv.text(&tt2, g, x + 7.0, yb + (bh - cv.line_h(&tt2)) / 2.0, bw[i]);
            cv.hit(x, yb, bw[i], bh, *id);
            x += bw[i];
        }
        let _ = PCWSTR::null();
        total
    }
}
