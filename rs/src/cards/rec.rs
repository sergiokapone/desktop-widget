// Запис екрана через ffmpeg (картка з'являється, лише коли ffmpeg.exe є в PATH). Налаштування - з config.json (ключі rec*), нічого більше не потрібно.
// Пауза = поточний відрізок зупиняється, після відновлення пишеться новий; при «Стоп» відрізки склеюються без перекодування.
// Кілька моніторів = окремий файл і окремий процес ffmpeg для кожного.
use crate::card::*;
use crate::gfx::*;
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const NO_WINDOW: u32 = 0x0800_0000;

#[derive(PartialEq, Clone, Copy)]
enum St {
    Idle,
    Rec,
    Paused,
    Finishing,
}

struct Proc {
    child: Child,
    err: Arc<Mutex<String>>,
}

struct Ini {
    fps: u32,
    encoder: u8,
    quality: u32,
    mkv: bool,
    out_dir: String,
    mic: bool,
    mic_name: String,
}

/// Налаштування запису з config.json віджета (усі ключі необов'язкові): recFps, recQuality, recEncoder (auto|qsv|x264),
/// recContainer (mp4|mkv), recDir (тека збереження), recMic (true|false), recMicName (назва пристрою dshow)
fn read_cfg(cfg: &crate::cfg::Cfg) -> Ini {
    let out_dir = cfg.s("recDir", "");
    Ini {
        fps: (cfg.i("recFps", 30).clamp(5, 120)) as u32,
        encoder: match cfg.s("recEncoder", "auto").as_str() {
            "qsv" => 1,
            "x264" => 2,
            _ => 0,
        },
        quality: (cfg.i("recQuality", 25).clamp(10, 40)) as u32,
        mkv: cfg.s("recContainer", "mp4") == "mkv",
        out_dir: if out_dir.is_empty() { videos_dir() } else { out_dir },
        mic: cfg.b("recMic", true),
        mic_name: cfg.s("recMicName", ""),
    }
}

/// Справжня «Відео» Windows (FOLDERID_Videos, може бути переміщена на інший диск); запасний варіант - %USERPROFILE%\Videos
fn videos_dir() -> String {
    unsafe {
        use windows::Win32::UI::Shell::{FOLDERID_Videos, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None) {
            let r = p.to_string().ok();
            windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
            if let Some(r) = r {
                return r;
            }
        }
    }
    format!("{}\\Videos", std::env::var("USERPROFILE").unwrap_or_else(|_| "C:".into()))
}

fn find_ffmpeg() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join("ffmpeg.exe")).find(|p| p.is_file())
}

fn monitor_count() -> u32 {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CMONITORS};
    unsafe { GetSystemMetrics(SM_CMONITORS).max(1) as u32 }
}

fn quiet(ff: &Path) -> Command {
    let mut c = Command::new(ff);
    c.creation_flags(NO_WINDOW).stdin(Stdio::null());
    c
}

fn list_audio(ff: &Path) -> Vec<String> {
    let Ok(out) = quiet(ff).args(["-hide_banner", "-list_devices", "true", "-f", "dshow", "-i", "dummy"]).output() else { return vec![] };
    let mut v = vec![];
    for l in String::from_utf8_lossy(&out.stderr).lines() {
        if let Some(e) = l.trim_end().strip_suffix("(audio)") {
            if let (Some(a), Some(b)) = (e.find('"'), e.rfind('"')) {
                if b > a {
                    v.push(e[a + 1..b].to_string());
                }
            }
        }
    }
    v
}

fn qsv_works(ff: &Path) -> bool {
    quiet(ff)
        .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc=size=640x360:rate=5", "-frames:v", "3", "-c:v", "h264_qsv", "-f", "null", "-"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// «q» у stdin = коректне завершення файлу; чекаємо вихід (до 15 с), інакше вбиваємо
fn finish(mut p: Proc) {
    if let Some(si) = p.child.stdin.as_mut() {
        let _ = si.write_all(b"q");
        let _ = si.flush();
    }
    let t = Instant::now();
    loop {
        if let Ok(Some(_)) = p.child.try_wait() {
            break;
        }
        if t.elapsed() > Duration::from_secs(15) {
            let _ = p.child.kill();
            let _ = p.child.wait();
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn concat(ff: &Path, parts: &[PathBuf], out: &Path) -> Result<(), String> {
    let parts: Vec<&PathBuf> = parts.iter().filter(|p| std::fs::metadata(p).map(|m| m.len() > 1000).unwrap_or(false)).collect();
    match parts.len() {
        0 => return Err("файл не створено".into()),
        1 => return std::fs::rename(parts[0], out).map_err(|e| e.to_string()),
        _ => {}
    }
    let list = out.with_extension("txt");
    let body: String = parts.iter().map(|p| format!("file '{}'\n", p.to_string_lossy().replace('\\', "/").replace('\'', "'\\''"))).collect();
    std::fs::write(&list, body).map_err(|e| e.to_string())?;
    let ok = quiet(ff)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "concat", "-safe", "0", "-i"])
        .arg(&list)
        .args(["-c", "copy"])
        .arg(out)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let _ = std::fs::remove_file(&list);
    if ok {
        for p in parts {
            let _ = std::fs::remove_file(p);
        }
        Ok(())
    } else {
        Err("не вдалось склеїти відрізки (вони залишились поруч)".into())
    }
}

/// Рівень мікрофона (пік 0..1000) з WASAPI-вимірювача типового пристрою запису; працює, лише коли `want` = true
fn meter_thread(want: Arc<AtomicBool>, level: Arc<AtomicU32>) {
    use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::*;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let mut meter: Option<IAudioMeterInformation> = None;
        loop {
            if !want.load(Ordering::Relaxed) {
                meter = None;
                level.store(0, Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(250));
                continue;
            }
            if meter.is_none() {
                meter = (|| -> windows::core::Result<IAudioMeterInformation> {
                    let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                    let dev = en.GetDefaultAudioEndpoint(eCapture, eConsole)?;
                    dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None)
                })()
                .ok();
                if meter.is_none() {
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
            }
            match meter.as_ref().unwrap().GetPeakValue() {
                Ok(v) => level.store((v.clamp(0.0, 1.0) * 1000.0) as u32, Ordering::Relaxed),
                Err(_) => meter = None,
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

pub struct Rec {
    want: Arc<AtomicBool>,
    level: Arc<AtomicU32>,
    shown: f32,
    drawn_q: i32,
    last_q: Instant,
    ff: Option<PathBuf>,
    last_check: u64,
    ini: Ini,
    mons: u32,
    sel: Vec<bool>,
    mic: bool,
    audio: Arc<Mutex<Option<Vec<String>>>>,
    qsv: Arc<Mutex<Option<bool>>>,
    probed: bool,
    st: St,
    procs: Vec<Proc>,
    parts: Vec<Vec<PathBuf>>, // на монітор: відрізки по порядку
    finals: Vec<PathBuf>,
    pending: Vec<JoinHandle<()>>,
    acc: Duration,
    since: Option<Instant>,
    msg: String,
    msg_bad: bool,
    last_file: Option<PathBuf>,
    stamp: String,
}

impl Rec {
    pub fn new(env: &Env) -> Rec {
        let ff = find_ffmpeg();
        let ini = read_cfg(&env.cfg);
        let mons = monitor_count();
        let mut sel = vec![false; mons as usize];
        sel[0] = true;
        let mic = ini.mic;
        let (want, level) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU32::new(0)));
        {
            let (w2, l2) = (want.clone(), level.clone());
            std::thread::spawn(move || meter_thread(w2, l2));
        }
        let mut r = Rec {
            want,
            level,
            shown: 0.0,
            drawn_q: -1,
            last_q: Instant::now(),
            ff,
            last_check: 0,
            ini,
            mons,
            sel,
            mic,
            audio: Arc::new(Mutex::new(None)),
            qsv: Arc::new(Mutex::new(None)),
            probed: false,
            st: St::Idle,
            procs: vec![],
            parts: vec![],
            finals: vec![],
            pending: vec![],
            acc: Duration::ZERO,
            since: None,
            msg: String::new(),
            msg_bad: false,
            last_file: None,
            stamp: String::new(),
        };
        r.probe();
        r
    }

    fn probe(&mut self) {
        if self.probed {
            return;
        }
        let Some(ff) = self.ff.clone() else { return };
        self.probed = true;
        let (a, f1) = (self.audio.clone(), ff.clone());
        std::thread::spawn(move || *a.lock().unwrap() = Some(list_audio(&f1)));
        let q = self.qsv.clone();
        std::thread::spawn(move || *q.lock().unwrap() = Some(qsv_works(&ff)));
    }

    fn elapsed(&self) -> Duration {
        self.acc + self.since.map(|s| s.elapsed()).unwrap_or_default()
    }

    /// запускає по одному ffmpeg на вибраний монітор, у новий відрізок
    fn spawn_all(&mut self) -> Result<(), String> {
        let ff = self.ff.clone().ok_or("ffmpeg не знайдено")?;
        let mic = if self.mic {
            let l = self.audio.lock().unwrap().clone().unwrap_or_default();
            if self.ini.mic_name.is_empty() { l.first().cloned() } else { Some(self.ini.mic_name.clone()) }
        } else {
            None
        };
        let use_qsv = match self.ini.encoder {
            1 => true,
            2 => false,
            _ => (*self.qsv.lock().unwrap()).unwrap_or(false),
        };
        let ext = if self.ini.mkv { "mkv" } else { "mp4" };
        let mut started = 0;
        for m in 0..self.mons as usize {
            if !self.sel[m] {
                continue;
            }
            let part = self.parts[m].len() + 1;
            let file = Path::new(&self.ini.out_dir).join(format!("screen_{}_m{}_part{}.{}", self.stamp, m + 1, part, ext));
            let mut a: Vec<String> = vec!["-hide_banner".into(), "-y".into(), "-f".into(), "lavfi".into(), "-i".into(), format!("ddagrab=framerate={}:output_idx={}", self.ini.fps, m)];
            if let Some(d) = &mic {
                a.extend(["-f".into(), "dshow".into(), "-i".into(), format!("audio={d}")]);
            }
            let pix = if use_qsv { "nv12" } else { "yuv420p" };
            // ddagrab віддає кадр лише коли екран змінився: fps дублює кадри до сталої частоти, інакше відео «рване»
            a.extend(["-vf".into(), format!("hwdownload,format=bgra,format={pix},fps={}", self.ini.fps)]);
            let q = self.ini.quality.to_string();
            if use_qsv {
                a.extend(["-c:v".into(), "h264_qsv".into(), "-global_quality".into(), q]);
            } else {
                a.extend(["-c:v".into(), "libx264".into(), "-preset".into(), "ultrafast".into(), "-crf".into(), q]);
            }
            if mic.is_some() {
                a.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "160k".into()]);
            }
            a.push(file.to_string_lossy().into_owned());
            let mut c = Command::new(&ff).args(&a).creation_flags(NO_WINDOW).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
            let err = Arc::new(Mutex::new(String::new()));
            if let Some(mut e) = c.stderr.take() {
                let st = err.clone();
                std::thread::spawn(move || {
                    let (mut buf, mut line) = ([0u8; 4096], Vec::<u8>::new());
                    while let Ok(n) = e.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        for &b in &buf[..n] {
                            if b == b'\r' || b == b'\n' {
                                if !line.is_empty() {
                                    *st.lock().unwrap() = String::from_utf8_lossy(&line).into_owned();
                                    line.clear();
                                }
                            } else {
                                line.push(b);
                            }
                        }
                    }
                });
            }
            self.parts[m].push(file);
            self.procs.push(Proc { child: c, err });
            started += 1;
        }
        if started == 0 {
            return Err("не вибрано монітор".into());
        }
        Ok(())
    }

    fn start(&mut self) {
        self.msg.clear();
        self.msg_bad = false;
        if let Err(e) = std::fs::create_dir_all(&self.ini.out_dir) {
            self.msg = format!("Тека: {e}");
            self.msg_bad = true;
            return;
        }
        let t = chrono::Local::now();
        self.stamp = t.format("%Y-%m-%d_%H-%M-%S").to_string();
        self.parts = vec![vec![]; self.mons as usize];
        self.finals.clear();
        for m in 0..self.mons as usize {
            if self.sel[m] {
                let ext = if self.ini.mkv { "mkv" } else { "mp4" };
                self.finals.push(Path::new(&self.ini.out_dir).join(format!("screen_{}_m{}.{}", self.stamp, m + 1, ext)));
            }
        }
        self.acc = Duration::ZERO;
        match self.spawn_all() {
            Ok(()) => {
                self.since = Some(Instant::now());
                self.st = St::Rec;
            }
            Err(e) => {
                self.msg = e;
                self.msg_bad = true;
                self.stop_procs(false);
            }
        }
    }

    /// зупиняє поточні процеси у фоні (не блокує віджет)
    fn stop_procs(&mut self, _final: bool) {
        for p in std::mem::take(&mut self.procs) {
            self.pending.push(std::thread::spawn(move || finish(p)));
        }
    }

    fn pause(&mut self) {
        self.acc = self.elapsed();
        self.since = None;
        self.stop_procs(false);
        self.st = St::Paused;
    }

    fn resume(&mut self) {
        match self.spawn_all() {
            Ok(()) => {
                self.since = Some(Instant::now());
                self.st = St::Rec;
            }
            Err(e) => {
                self.msg = e;
                self.msg_bad = true;
            }
        }
    }

    fn stop(&mut self, env: &Env) {
        self.acc = self.elapsed();
        self.since = None;
        self.stop_procs(true);
        self.st = St::Finishing;
        let (ff, pending, parts, finals) = (self.ff.clone(), std::mem::take(&mut self.pending), self.parts.iter().filter(|p| !p.is_empty()).cloned().collect::<Vec<_>>(), self.finals.clone());
        env.spawn("rec|done", move || {
            for h in pending {
                let _ = h.join();
            }
            let ff = ff.ok_or("ffmpeg не знайдено")?;
            let mut done = vec![];
            let mut errs = vec![];
            for (p, f) in parts.iter().zip(finals.iter()) {
                match concat(&ff, p, f) {
                    Ok(()) => done.push(f.to_string_lossy().into_owned()),
                    Err(e) => errs.push(e),
                }
            }
            if done.is_empty() {
                Err(errs.join("; "))
            } else {
                Ok(done.join("\n"))
            }
        });
    }

    /// відкриває щойно записане відео у плеєрі за замовчуванням; значок зникає, таймер скидається
    fn open_last(&mut self) {
        if let Some(f) = self.last_file.take() {
            if f.is_file() {
                let _ = Command::new("cmd").args(["/C", "start", ""]).arg(&f).creation_flags(NO_WINDOW).spawn();
            }
        }
        self.acc = Duration::ZERO;
        self.msg.clear();
        self.msg_bad = false;
    }

    fn open_dir(&self) {
        let _ = std::fs::create_dir_all(&self.ini.out_dir);
        let _ = Command::new("explorer.exe").arg(&self.ini.out_dir).spawn();
    }
}

impl Card for Rec {
    fn key(&self) -> String {
        "rec".into()
    }
    fn title(&self) -> Option<String> {
        Some("Запис екрана".into())
    }
    fn visible(&self) -> bool {
        self.ff.is_some()
    }
    fn warn(&self) -> u8 {
        match self.st {
            St::Rec => 2,
            St::Paused => 1,
            _ => 0,
        }
    }
    fn refresh(&mut self) {
        self.last_check = 0;
    }
    fn dirty(&mut self) -> bool {
        let on = self.ff.is_some() && self.mic && self.st != St::Finishing;
        self.want.store(on, Ordering::Relaxed);
        if !on {
            self.shown = 0.0;
            return false;
        }
        // дБ-шкала -60..0: швидко росте, повільно спадає; перемальовуємо, лише коли смужка зсунулась хоча б на 1/40 ширини
        let raw = self.level.load(Ordering::Relaxed) as f32 / 1000.0;
        let f = if raw > 0.002 { ((20.0 * raw.log10() + 54.0) / 54.0).clamp(0.0, 1.0) } else { 0.0 };
        self.shown = if f > self.shown { f } else { (self.shown - 0.05).max(f) };
        let q = (self.shown * 24.0).round() as i32;
        // не частіше ~12 разів на секунду і лише при помітному зсуві смужки
        q != self.drawn_q && self.last_q.elapsed() >= Duration::from_millis(80)
    }
    fn tick(&mut self, env: &mut Env) {
        // ffmpeg міг з'явитися/зникнути в PATH
        if self.st == St::Idle && (env.tick >= self.last_check + 60 || self.last_check == 0) {
            self.last_check = env.tick.max(1);
            self.ff = find_ffmpeg();
            self.mons = monitor_count();
            if self.sel.len() != self.mons as usize {
                self.sel = vec![false; self.mons as usize];
                self.sel[0] = true;
            }
            self.probe();
        }
        // ffmpeg упав під час запису
        if self.st == St::Rec {
            let mut dead = None;
            for p in self.procs.iter_mut() {
                if let Ok(Some(_)) = p.child.try_wait() {
                    dead = Some(p.err.lock().unwrap().clone());
                }
            }
            if let Some(e) = dead {
                env.log(&format!("rec: ffmpeg вийшов сам: {e}"));
                self.msg = format!("ffmpeg зупинився: {e}");
                self.msg_bad = true;
                self.stop(env);
            }
        }
    }
    fn data(&mut self, sub: &str, res: Result<String, String>, env: &mut Env) {
        if sub != "done" {
            return;
        }
        self.st = St::Idle;
        self.acc = Duration::ZERO; // після запису таймер знову 00:00
        match res {
            Ok(files) => {
                self.last_file = files.lines().next().map(PathBuf::from);
                let n = files.lines().count();
                if !self.msg_bad {
                    self.msg = if n > 1 { format!("Збережено {n} файли") } else { "Збережено".to_string() };
                }
                env.toast.push(("Запис завершено".into(), files));
            }
            Err(e) => {
                self.msg = e.clone();
                self.msg_bad = true;
                env.toast.push(("Запис не вдався".into(), e));
            }
        }
        env.log(&format!("rec: {}", self.msg));
    }
    fn click(&mut self, id: i32, env: &mut Env) {
        match id {
            300 if self.st == St::Idle => self.start(),
            301 => match self.st {
                St::Rec => self.pause(),
                St::Paused => self.resume(),
                _ => {}
            },
            302 if matches!(self.st, St::Rec | St::Paused) => self.stop(env),
            303 if self.st == St::Idle => self.mic = !self.mic,
            304 if self.st == St::Idle => self.open_last(),
            305 if self.st == St::Idle => self.open_dir(),
            10..=19 if self.st == St::Idle => {
                let i = (id - 10) as usize;
                if i < self.sel.len() {
                    self.sel[i] = !self.sel[i];
                    if !self.sel.iter().any(|x| *x) {
                        self.sel[i] = true;
                    }
                }
            }
            _ => {}
        }
    }
    fn content(&mut self, cv: &mut Cv, w: f32, env: &Env) -> f32 {
        let secs = self.elapsed().as_secs();
        let (col, sub) = match self.st {
            St::Idle => ("#B3C0CD", if self.msg.is_empty() { "Готовий".to_string() } else { self.msg.clone() }),
            St::Rec => ("#FF5A4D", "Запис".to_string()),
            St::Paused => ("#FFB547", "На паузі".to_string()),
            St::Finishing => ("#47A8FF", "Зберігаю…".to_string()),
        };
        let txt = if secs >= 3600 { format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60) } else { format!("{:02}:{:02}", secs / 60, secs % 60) };
        let disp = T::new(24.0).light().c(col).center();
        let subc = if self.msg_bad && self.st == St::Idle { "#FF8A80" } else { "#8FA3B5" };
        let subt = T::new(9.0).c(subc).op(0.85).center();
        let pill = T::new(9.5).semi();
                let y_disp = -2.0;
        let y_sub = y_disp + cv.line_h(&disp);
        let y_pill = y_sub + cv.line_h(&subt) + 6.0;
        let pill_h = cv.line_h(&pill) + 4.0; // + 4 у пігулці ph
        let nrows = 1.0;
        let y_meter = y_pill + nrows * (pill_h + 8.0) - 1.0;
        let y_btn = y_meter + 8.0;
        let btn_h = 26.0;
        let total = y_btn + 4.0 + btn_h;
        if cv.dry {
            return total;
        }
        cv.text(&disp, &txt, 0.0, y_disp, w);
        if self.st == St::Rec {
            // червона крапка блимає щосекунди (віджет перемальовується щосекунди)
            let tw = cv.width(&subt, &sub);
            let sh = cv.line_h(&subt);
            let lit = env.now.timestamp() % 2 == 0;
            let dx = (w - tw) / 2.0 - 6.0;
            cv.rect(dx, y_sub + sh / 2.0 - 4.0, 8.0, 8.0, 4.0, hex(if lit { "#FFFF3B30" } else { "#40FF3B30" }));
            cv.text(&subt, &sub, 6.0, y_sub, w);
        } else {
            cv.text(&subt, &sub, 0.0, y_sub, w);
        }
        // один рядок піктограм: монітор + цифра (можна обрати обидва - по файлу на екран) і мікрофон
        let idle = self.st == St::Idle;
        let ph = pill_h + 4.0;
        let gi = T::new(12.0).mdl();
        let dig = T::new(10.5).semi();
        let mut items: Vec<(&str, String, i32, bool)> = vec![];
        for m in 0..self.mons.min(4) as i32 {
            items.push(("\u{E7F4}", format!("{}", m + 1), 10 + m, self.sel.get(m as usize).copied().unwrap_or(false)));
        }
        items.push(("\u{E720}", String::new(), 303, self.mic));
        let gw = cv.width(&gi, "\u{E7F4}");
        let widths: Vec<f32> = items.iter().map(|(g, d, _, _)| cv.width(&gi, g) + if d.is_empty() { 0.0 } else { 4.0 + cv.width(&dig, d) } + 18.0).collect();
        let _ = gw;
        let total_w: f32 = widths.iter().sum::<f32>() + 5.0 * (items.len() as f32 - 1.0);
        let mut x = (w - total_w) / 2.0;
        for (i, (g, d, id, on)) in items.iter().enumerate() {
            let hov = idle && cv.hov(*id);
            let bg = if *on { if hov { "#A63A92F0" } else { "#8C2F7FD6" } } else if hov { "#38FFFFFF" } else { "#1AFFFFFF" };
            cv.rect(x, y_pill, widths[i], ph, ph / 2.0, hex(bg));
            let tc = if !idle { "#7F8B97" } else if *on { "#FFFFFF" } else { "#AEBDCA" };
            let gt = gi.clone().c(tc);
            let mut tx = x + 9.0;
            cv.text(&gt, g, tx, y_pill + (ph - cv.line_h(&gt)) / 2.0, widths[i]);
            if !d.is_empty() {
                tx += cv.width(&gi, g) + 4.0;
                let dt = dig.clone().c(tc);
                cv.text(&dt, d, tx, y_pill + (ph - cv.line_h(&dt)) / 2.0, widths[i]);
            }
            if idle {
                cv.hit(x, y_pill, widths[i], ph, *id);
            }
            x += widths[i] + 5.0;
        }
        // індикатор рівня мікрофона (дБ-шкала -60..0, швидко росте, повільно спадає)
        {
            self.drawn_q = (self.shown * 24.0).round() as i32;
            self.last_q = Instant::now();
            let mw = w - 8.0;
            cv.rect(4.0, y_meter, mw, 4.0, 2.0, hex("#22FFFFFF"));
            if self.mic && self.shown > 0.01 {
                let c = if self.shown > 0.92 { "#FF5A4D" } else if self.shown > 0.75 { "#FFB547" } else { "#47C97A" };
                cv.rect(4.0, y_meter, (mw * self.shown).max(4.0), 4.0, 2.0, hex(c));
            }
        }
        // кнопки: головна дія - велика червона «пігулка», решта - значки однакового розміру
        let by = y_btn + 4.0;
        let mut gl: Vec<(&str, i32, &str)> = vec![];
        match self.st {
            St::Idle => {}
            St::Rec => {
                gl.push(("\u{E769}", 301, "#FFFFFF"));
                gl.push(("\u{E71A}", 302, "#FFFFFF"));
            }
            St::Paused => {
                gl.push(("\u{E768}", 301, "#47C97A"));
                gl.push(("\u{E71A}", 302, "#FFFFFF"));
            }
            St::Finishing => {}
        }
        let it = T::new(15.0).mdl();
        let bwid = 30.0;
        let rec_w = if self.st == St::Idle { 54.0 } else { 0.0 };
        let all = rec_w + gl.len() as f32 * bwid + if rec_w > 0.0 && !gl.is_empty() { 6.0 } else { 0.0 };
        let mut x = (w - all) / 2.0;
        if rec_w > 0.0 {
            let hov = cv.hov(300);
            cv.rect(x, by, rec_w, btn_h, btn_h / 2.0, hex(if hov { "#FFE5564A" } else { "#FFCF3D33" }));
            cv.rect(x + rec_w / 2.0 - 5.0, by + btn_h / 2.0 - 5.0, 10.0, 10.0, 5.0, hex("#FFFFFFFF"));
            cv.hit(x, by, rec_w, btn_h, 300);
            if env.cfg.b("cardActions", true) {
                let it = T::new(15.0).mdl();
                let side = |g: &str, id: i32, sx: f32, cv: &mut Cv| {
                    let hov = cv.hov(id);
                    cv.rect(sx, by, bwid, btn_h, btn_h / 2.0, hex(if hov { "#3AFFFFFF" } else { "#18FFFFFF" }));
                    let t = it.clone().c("#D5DEE7");
                    let th = cv.line_h(&t);
                    cv.text(&t, g, sx + (bwid - cv.width(&t, g)) / 2.0, by + (btn_h - th) / 2.0, bwid);
                    cv.hit(sx, by, bwid, btn_h, id);
                };
                side("\u{E8B7}", 305, x - 6.0 - bwid, cv);
                if self.last_file.as_ref().map_or(false, |f| f.is_file()) {
                    side("\u{E714}", 304, x + rec_w + 6.0, cv);
                }
            }
            x += rec_w + 6.0;
        }
        for (g, id, c) in gl.iter() {
            let hov = cv.hov(*id);
            cv.rect(x, by, bwid, btn_h, btn_h / 2.0, hex(if hov { "#3AFFFFFF" } else { "#18FFFFFF" }));
            let t = it.clone().c(c);
            let th = cv.line_h(&t);
            cv.text(&t, g, x + (bwid - cv.width(&t, g)) / 2.0, by + (btn_h - th) / 2.0, bwid);
            cv.hit(x, by, bwid, btn_h, *id);
            x += bwid;
        }
        total
    }
}
