// Запис екрана через ffmpeg (картка з'являється, лише коли ffmpeg.exe є в PATH). Налаштування - з config.json (ключі rec*), нічого більше не потрібно.
// Звук як в OBS: два незалежні джерела - мікрофон (WASAPI capture) і системний звук (WASAPI loopback: Meet, Zoom, браузер, навушники)
// з індикаторами рівня, повзунками гучності й живим мікшуванням у реальному часі через іменований канал у ffmpeg.
// Пауза = поточний відрізок зупиняється, після відновлення пишеться новий; при «Стоп» відрізки склеюються без перекодування.
// Кнопки моніторів працюють як перемикач: завжди вибраний один активний екран.
use crate::card::*;
use crate::gfx::*;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const NO_WINDOW: u32 = 0x0800_0000;
const OUT_RATE: u32 = 48_000;
static PIPE_SEQ: AtomicU64 = AtomicU64::new(1);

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
    sys: bool,
    mic_vol: u32,
    sys_vol: u32,
    mic_name: String,
}

/// Живий стан аудіомікшера (читають і індикатор рівня, і потоки запису; можна крутити навіть під час запису)
struct AudioCtrl {
    mic_on: AtomicBool,
    sys_on: AtomicBool,
    mic_vol: AtomicU32, // 0..=100
    sys_vol: AtomicU32, // 0..=100
}

struct AudioSession {
    stop: Arc<AtomicBool>,
    pipes: Vec<String>,
    handle: Option<JoinHandle<()>>,
}

impl AudioSession {
    fn shutdown(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // якщо якийсь ffmpeg упав до відкриття каналу, коротко підключаємось, щоб розблокувати ConnectNamedPipe
        for name in &self.pipes {
            poke_pipe(name);
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// Налаштування запису з config.json віджета (усі ключі необов'язкові):
/// recFps, recQuality, recEncoder (auto|qsv|x264), recContainer (mp4|mkv), recDir,
/// recMic (true|false), recSys (true|false), recMicVol (0..100), recSysVol (0..100), recMicName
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
        mic: cfg.b("recMic", false),
        sys: cfg.b("recSys", false),
        mic_vol: (cfg.i("recMicVol", 100).clamp(0, 100)) as u32,
        sys_vol: (cfg.i("recSysVol", 100).clamp(0, 100)) as u32,
        mic_name: cfg.s("recMicName", ""),
    }
}

/// recButton: що робить кнопка, яка з'являється після запису
pub const BUTTON_MODES: [&str; 3] = ["open", "copy", "both"];

pub fn button_mode(cfg: &crate::cfg::Cfg) -> usize {
    let m = cfg.s("recButton", "open").to_lowercase();
    BUTTON_MODES.iter().position(|x| *x == m).unwrap_or(0)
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

fn qsv_works(ff: &Path) -> bool {
    quiet(ff)
        .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc=size=640x360:rate=5", "-frames:v", "3", "-c:v", "h264_qsv", "-f", "null", "-"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn create_out_pipe(name: &str) -> Result<isize, String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows::Win32::Storage::FileSystem::PIPE_ACCESS_OUTBOUND;
    use windows::Win32::System::Pipes::{CreateNamedPipeW, PIPE_TYPE_BYTE, PIPE_WAIT};
    let w = wide(name);
    let h = unsafe { CreateNamedPipeW(PCWSTR(w.as_ptr()), PIPE_ACCESS_OUTBOUND, PIPE_TYPE_BYTE | PIPE_WAIT, 1, 65536, 0, 0, None) };
    if h == INVALID_HANDLE_VALUE || h.is_invalid() {
        return Err("не вдалося створити аудіоканал".into());
    }
    Ok(h.0 as isize)
}

fn poke_pipe(name: &str) {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, GENERIC_READ};
    use windows::Win32::Storage::FileSystem::{CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    let w = wide(name);
    unsafe {
        if let Ok(h) = CreateFileW(PCWSTR(w.as_ptr()), GENERIC_READ.0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None) {
            let _ = CloseHandle(h);
        }
    }
}

/// Шукає мікрофон за частиною назви (recMicName), інакше повертає типовий пристрій запису Windows
unsafe fn find_capture_device(en: &windows::Win32::Media::Audio::IMMDeviceEnumerator, want_name: &str) -> windows::core::Result<windows::Win32::Media::Audio::IMMDevice> {
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Media::Audio::{eCapture, eConsole, DEVICE_STATE_ACTIVE};
    use windows::Win32::System::Com::STGM_READ;
    if !want_name.is_empty() {
        let want = want_name.to_lowercase();
        let pkey = PROPERTYKEY { fmtid: windows::core::GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 14 };
        if let Ok(col) = en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) {
            if let Ok(n) = col.GetCount() {
                for i in 0..n {
                    if let Ok(dev) = col.Item(i) {
                        if let Ok(ps) = dev.OpenPropertyStore(STGM_READ) {
                            if let Ok(val) = ps.GetValue(&pkey) {
                                if val.to_string().to_lowercase().contains(&want) {
                                    return Ok(dev);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    en.GetDefaultAudioEndpoint(eCapture, eConsole)
}

/// М'яке обмеження піків при сумуванні мікрофона й системного звуку: до 0.90 лінійно, вище плавно затискає до ±1.0
#[inline]
fn soft_clip(x: f32) -> f32 {
    let a = x.abs();
    if a <= 0.9 {
        x
    } else {
        x.signum() * (0.9 + 0.1 * ((a - 0.9) * 10.0).tanh())
    }
}

/// Потік захоплення одного WASAPI-джерела (мікрофон або системний loopback) -> 48 кГц стерео f32 у буфер
fn capture_thread(loopback: bool, mic_name: String, on: Arc<AtomicBool>, stop: Arc<AtomicBool>, buf: Arc<Mutex<VecDeque<(f32, f32)>>>) {
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::*;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        while !stop.load(Ordering::Relaxed) {
            if !on.load(Ordering::Relaxed) {
                buf.lock().unwrap().clear();
                std::thread::sleep(Duration::from_millis(25));
                continue;
            }
            let opened: windows::core::Result<(IAudioClient, IAudioCaptureClient, usize, u32, u16, bool)> = (|| {
                let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                let dev = if loopback { en.GetDefaultAudioEndpoint(eRender, eConsole)? } else { find_capture_device(&en, &mic_name)? };
                let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
                let pwfx = client.GetMixFormat()?;
                let wfx = *pwfx;
                let ch = wfx.nChannels.max(1) as usize;
                let rate = wfx.nSamplesPerSec.max(8000);
                let bits = wfx.wBitsPerSample;
                let is_float = wfx.wFormatTag == 3 || (wfx.wFormatTag == 0xFFFE && (*(pwfx as *const WAVEFORMATEXTENSIBLE)).SubFormat.data1 == 3);
                let flags = if loopback { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0 };
                let init = client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, pwfx, None);
                CoTaskMemFree(Some(pwfx as *const _));
                init?;
                let cap: IAudioCaptureClient = client.GetService()?;
                client.Start()?;
                Ok((client, cap, ch, rate, bits, is_float))
            })();
            let Ok((client, cap, ch, rate, bits, is_float)) = opened else {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            };
            let mut prev = (0.0f32, 0.0f32);
            let mut pos = 0.0f64;
            let mut raw = Vec::<(f32, f32)>::with_capacity(2048);
            let mut resampled = Vec::<(f32, f32)>::with_capacity(2048);
            while !stop.load(Ordering::Relaxed) && on.load(Ordering::Relaxed) {
                let mut ok = true;
                loop {
                    let pkt = match cap.GetNextPacketSize() {
                        Ok(n) => n,
                        Err(_) => {
                            ok = false;
                            break;
                        }
                    };
                    if pkt == 0 {
                        break;
                    }
                    let mut ptr = std::ptr::null_mut();
                    let mut nframes = 0u32;
                    let mut bflags = 0u32;
                    if cap.GetBuffer(&mut ptr, &mut nframes, &mut bflags, None, None).is_err() {
                        ok = false;
                        break;
                    }
                    if nframes > 0 {
                        let nf = nframes as usize;
                        raw.clear();
                        let silent = ptr.is_null() || (bflags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0;
                        if silent {
                            raw.resize(nf, (0.0, 0.0));
                        } else if is_float && bits == 32 {
                            let sl = std::slice::from_raw_parts(ptr as *const f32, nf * ch);
                            for f in sl.chunks_exact(ch) {
                                let (mut l, mut r) = if ch == 1 { (f[0], f[0]) } else { (f[0], f[1]) };
                                if ch >= 6 {
                                    // 5.1/7.1: додаємо центральний канал (голоси) в L і R
                                    let c = f[2] * 0.707;
                                    l += c;
                                    r += c;
                                }
                                raw.push((l, r));
                            }
                        } else if !is_float && bits == 16 {
                            let sl = std::slice::from_raw_parts(ptr as *const i16, nf * ch);
                            for f in sl.chunks_exact(ch) {
                                let s0 = f[0] as f32 / 32768.0;
                                let s1 = if ch == 1 { s0 } else { f[1] as f32 / 32768.0 };
                                raw.push((s0, s1));
                            }
                        } else if !is_float && bits == 32 {
                            let sl = std::slice::from_raw_parts(ptr as *const i32, nf * ch);
                            for f in sl.chunks_exact(ch) {
                                let s0 = f[0] as f32 / 2_147_483_648.0;
                                let s1 = if ch == 1 { s0 } else { f[1] as f32 / 2_147_483_648.0 };
                                raw.push((s0, s1));
                            }
                        } else {
                            raw.resize(nf, (0.0, 0.0));
                        }
                        if !raw.is_empty() {
                            resampled.clear();
                            if rate == OUT_RATE {
                                resampled.extend_from_slice(&raw);
                            } else {
                                let n = raw.len();
                                let step = rate as f64 / OUT_RATE as f64;
                                while pos < (n as f64) - 1.0 {
                                    let idx = pos.floor() as isize;
                                    let frac = (pos - idx as f64) as f32;
                                    let a = if idx < 0 { prev } else { raw[idx as usize] };
                                    let b = raw[(idx + 1) as usize];
                                    resampled.push((a.0 + (b.0 - a.0) * frac, a.1 + (b.1 - a.1) * frac));
                                    pos += step;
                                }
                                prev = raw[n - 1];
                                pos -= n as f64;
                            }
                            if !resampled.is_empty() {
                                let mut q = buf.lock().unwrap();
                                q.extend(resampled.iter().copied());
                                // обмежуємо затримку до ~160 мс, щоб звук ніколи не відставав від відео
                                if q.len() > 7680 {
                                    let drop = q.len() - 4800;
                                    q.drain(..drop);
                                }
                            }
                        }
                    }
                    let _ = cap.ReleaseBuffer(nframes);
                }
                if !ok {
                    break; // пристрій відключили або змінили типовий - перевідкриємо
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            let _ = client.Stop();
            if !stop.load(Ordering::Relaxed) && on.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(150));
            }
        }
    }
}

/// Запускає потік мікшера: підключає канали ffmpeg, знімає мікрофон і системний звук через WASAPI і шле синхронний f32le 48 кГц стерео
fn start_audio_session(handles: Vec<isize>, pipes: Vec<String>, ctrl: Arc<AudioCtrl>, mic_name: String) -> AudioSession {
    use windows::Win32::Foundation::{CloseHandle, ERROR_PIPE_CONNECTED, HANDLE};
    use windows::Win32::Storage::FileSystem::WriteFile;
    use windows::Win32::System::Pipes::{ConnectNamedPipe, DisconnectNamedPipe};
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    let handle = std::thread::spawn(move || {
        let mut active: Vec<HANDLE> = Vec::with_capacity(handles.len());
        for raw_h in handles {
            let h = HANDLE(raw_h as *mut core::ffi::c_void);
            if s2.load(Ordering::Relaxed) {
                unsafe {
                    let _ = CloseHandle(h);
                }
                continue;
            }
            let conn = unsafe { ConnectNamedPipe(h, None) };
            let ok = match conn {
                Ok(()) => true,
                Err(e) => e.code() == ERROR_PIPE_CONNECTED.to_hresult(),
            };
            if ok && !s2.load(Ordering::Relaxed) {
                active.push(h);
            } else {
                unsafe {
                    let _ = CloseHandle(h);
                }
            }
        }
        if active.is_empty() {
            return;
        }
        let mic_buf = Arc::new(Mutex::new(VecDeque::<(f32, f32)>::with_capacity(4800)));
        let sys_buf = Arc::new(Mutex::new(VecDeque::<(f32, f32)>::with_capacity(4800)));
        let cap_stop = Arc::new(AtomicBool::new(false));
        let mic_on_flag = Arc::new(AtomicBool::new(ctrl.mic_on.load(Ordering::Relaxed)));
        let sys_on_flag = Arc::new(AtomicBool::new(ctrl.sys_on.load(Ordering::Relaxed)));
        let t_mic = {
            let (on, st, b) = (mic_on_flag.clone(), cap_stop.clone(), mic_buf.clone());
            std::thread::spawn(move || capture_thread(false, mic_name, on, st, b))
        };
        let t_sys = {
            let (on, st, b) = (sys_on_flag.clone(), cap_stop.clone(), sys_buf.clone());
            std::thread::spawn(move || capture_thread(true, String::new(), on, st, b))
        };
        let t0 = Instant::now();
        let mut sent_frames: u64 = 0;
        let mut out_bytes = Vec::<u8>::with_capacity(4800 * 8);
        let mut mic_chunk = Vec::<(f32, f32)>::with_capacity(2400);
        let mut sys_chunk = Vec::<(f32, f32)>::with_capacity(2400);
        while !active.is_empty() {
            let mon = ctrl.mic_on.load(Ordering::Relaxed);
            let son = ctrl.sys_on.load(Ordering::Relaxed);
            mic_on_flag.store(mon, Ordering::Relaxed);
            sys_on_flag.store(son, Ordering::Relaxed);
            let target = (t0.elapsed().as_secs_f64() * OUT_RATE as f64) as u64;
            let need = target.saturating_sub(sent_frames).min(4800) as usize;
            if need < 240 {
                if s2.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            mic_chunk.clear();
            if mon {
                let mut q = mic_buf.lock().unwrap();
                let take = need.min(q.len());
                mic_chunk.extend(q.drain(..take));
            }
            sys_chunk.clear();
            if son {
                let mut q = sys_buf.lock().unwrap();
                let take = need.min(q.len());
                sys_chunk.extend(q.drain(..take));
            }
            let mg = if mon { ctrl.mic_vol.load(Ordering::Relaxed) as f32 / 100.0 } else { 0.0 };
            let sg = if son { ctrl.sys_vol.load(Ordering::Relaxed) as f32 / 100.0 } else { 0.0 };
            out_bytes.clear();
            for i in 0..need {
                let (ml, mr) = mic_chunk.get(i).copied().unwrap_or((0.0, 0.0));
                let (sl, sr) = sys_chunk.get(i).copied().unwrap_or((0.0, 0.0));
                let l = soft_clip(ml * mg + sl * sg);
                let r = soft_clip(mr * mg + sr * sg);
                out_bytes.extend_from_slice(&l.to_le_bytes());
                out_bytes.extend_from_slice(&r.to_le_bytes());
            }
            sent_frames += need as u64;
            active.retain(|&h| {
                let mut wr = 0u32;
                let ok = unsafe { WriteFile(h, Some(&out_bytes), Some(&mut wr), None).is_ok() && wr as usize == out_bytes.len() };
                if !ok {
                    unsafe {
                        let _ = DisconnectNamedPipe(h);
                        let _ = CloseHandle(h);
                    }
                }
                ok
            });
            if s2.load(Ordering::Relaxed) {
                break;
            }
        }
        cap_stop.store(true, Ordering::Relaxed);
        for h in active {
            unsafe {
                let _ = DisconnectNamedPipe(h);
                let _ = CloseHandle(h);
            }
        }
        let _ = t_mic.join();
        let _ = t_sys.join();
    });
    AudioSession { stop, pipes, handle: Some(handle) }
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

/// Піки мікрофона і системного звуку (0..1000) з WASAPI IAudioMeterInformation; працює, лише коли відповідне джерело увімкнене
fn meter_thread(want_mic: Arc<AtomicBool>, want_sys: Arc<AtomicBool>, mic_lvl: Arc<AtomicU32>, sys_lvl: Arc<AtomicU32>, mic_name: String, run: Arc<AtomicBool>) {
    use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::*;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let mut m_mic: Option<IAudioMeterInformation> = None;
        let mut m_sys: Option<IAudioMeterInformation> = None;
        let mut retry_mic = Instant::now() - Duration::from_secs(5);
        let mut retry_sys = Instant::now() - Duration::from_secs(5);
        while run.load(Ordering::Relaxed) {
            let wm = want_mic.load(Ordering::Relaxed);
            let ws = want_sys.load(Ordering::Relaxed);
            if !wm {
                m_mic = None;
                mic_lvl.store(0, Ordering::Relaxed);
            }
            if !ws {
                m_sys = None;
                sys_lvl.store(0, Ordering::Relaxed);
            }
            if !wm && !ws {
                std::thread::sleep(Duration::from_millis(250));
                continue;
            }
            if wm && m_mic.is_none() && retry_mic.elapsed() >= Duration::from_secs(2) {
                retry_mic = Instant::now();
                m_mic = (|| -> windows::core::Result<IAudioMeterInformation> {
                    let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                    let dev = find_capture_device(&en, &mic_name)?;
                    dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None)
                })()
                .ok();
            }
            if ws && m_sys.is_none() && retry_sys.elapsed() >= Duration::from_secs(2) {
                retry_sys = Instant::now();
                m_sys = (|| -> windows::core::Result<IAudioMeterInformation> {
                    let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                    let dev = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
                    dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None)
                })()
                .ok();
            }
            if let Some(m) = &m_mic {
                match m.GetPeakValue() {
                    Ok(v) => mic_lvl.store((v.clamp(0.0, 1.0) * 1000.0) as u32, Ordering::Relaxed),
                    Err(_) => m_mic = None,
                }
            }
            if let Some(m) = &m_sys {
                match m.GetPeakValue() {
                    Ok(v) => sys_lvl.store((v.clamp(0.0, 1.0) * 1000.0) as u32, Ordering::Relaxed),
                    Err(_) => m_sys = None,
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

pub struct Rec {
    want_mic: Arc<AtomicBool>,
    want_sys: Arc<AtomicBool>,
    mic_lvl: Arc<AtomicU32>,
    sys_lvl: Arc<AtomicU32>,
    meter: Option<Arc<AtomicBool>>, // потік рівнів звуку працює, лише поки картку показано
    ctrl: Arc<AudioCtrl>,
    shown_mic: f32,
    shown_sys: f32,
    drawn_qm: i32,
    drawn_qs: i32,
    last_q: Instant,
    ff: Option<PathBuf>,
    last_check: u64,
    ini: Ini,
    mons: u32,
    mon: usize,
    mic: bool,
    sys: bool,
    mic_vol: u32,
    sys_vol: u32,
    audio_active: bool, // у поточному записі є аудіодоріжка (дозволяє крутити/м'ютити звук на льоту)
    hov_ch: Option<u8>, // 0 = мікрофон, 1 = системний звук (для колеса миші)
    qsv: Arc<Mutex<Option<bool>>>,
    probed: bool,
    st: St,
    procs: Vec<Proc>,
    audio_sess: Option<AudioSession>,
    parts: Vec<Vec<PathBuf>>, // на монітор: відрізки по порядку
    finals: Vec<PathBuf>,
    pending: Vec<JoinHandle<()>>,
    acc: Duration,
    since: Option<Instant>,
    msg: String,
    msg_bad: bool,
    last_file: Option<PathBuf>,
    stamp: String,
    saved: Arc<AtomicBool>, // фонове склеювання останнього запису закінчено
}

impl Rec {
    pub fn new(env: &Env) -> Rec {
        let ff = find_ffmpeg();
        let ini = read_cfg(&env.cfg);
        let mons = monitor_count();
        let (mic, sys, mic_vol, sys_vol) = (ini.mic, ini.sys, ini.mic_vol, ini.sys_vol);
        let (want_mic, want_sys) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (mic_lvl, sys_lvl) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        let ctrl = Arc::new(AudioCtrl {
            mic_on: AtomicBool::new(mic),
            sys_on: AtomicBool::new(sys),
            mic_vol: AtomicU32::new(mic_vol),
            sys_vol: AtomicU32::new(sys_vol),
        });
        Rec {
            want_mic,
            want_sys,
            mic_lvl,
            sys_lvl,
            meter: None,
            ctrl,
            shown_mic: 0.0,
            shown_sys: 0.0,
            drawn_qm: -1,
            drawn_qs: -1,
            last_q: Instant::now(),
            ff,
            last_check: 0,
            ini,
            mons,
            mon: 0,
            mic,
            sys,
            mic_vol,
            sys_vol,
            audio_active: false,
            hov_ch: None,
            qsv: Arc::new(Mutex::new(None)),
            probed: false,
            st: St::Idle,
            procs: vec![],
            audio_sess: None,
            parts: vec![],
            finals: vec![],
            pending: vec![],
            acc: Duration::ZERO,
            since: None,
            msg: String::new(),
            msg_bad: false,
            last_file: None,
            stamp: String::new(),
            saved: Arc::new(AtomicBool::new(true)),
        }
    }

    fn probe(&mut self) {
        if self.probed {
            return;
        }
        let Some(ff) = self.ff.clone() else { return };
        self.probed = true;
        let q = self.qsv.clone();
        std::thread::spawn(move || *q.lock().unwrap() = Some(qsv_works(&ff)));
    }

    fn sync_ctrl(&self) {
        self.ctrl.mic_on.store(self.mic, Ordering::Relaxed);
        self.ctrl.sys_on.store(self.sys, Ordering::Relaxed);
        self.ctrl.mic_vol.store(self.mic_vol, Ordering::Relaxed);
        self.ctrl.sys_vol.store(self.sys_vol, Ordering::Relaxed);
    }

    fn save_audio(&self, env: &mut Env) {
        if let Some(o) = env.cfg.v.as_object_mut() {
            o.insert("recMic".into(), serde_json::json!(self.mic));
            o.insert("recSys".into(), serde_json::json!(self.sys));
            o.insert("recMicVol".into(), serde_json::json!(self.mic_vol));
            o.insert("recSysVol".into(), serde_json::json!(self.sys_vol));
        }
        crate::shell::save_cfg(env);
        env.cfg_saved = true;
    }

    fn elapsed(&self) -> Duration {
        self.acc + self.since.map(|s| s.elapsed()).unwrap_or_default()
    }

    /// запускає по одному ffmpeg на вибраний монітор, у новий відрізок
    fn spawn_all(&mut self) -> Result<(), String> {
        let ff = self.ff.clone().ok_or("ffmpeg не знайдено")?;
        let use_audio = self.audio_active;
        self.sync_ctrl();
        let use_qsv = match self.ini.encoder {
            1 => true,
            2 => false,
            _ => (*self.qsv.lock().unwrap()).unwrap_or(false),
        };
        let ext = if self.ini.mkv { "mkv" } else { "mp4" };
        let mut started = 0;
        let mut pipe_handles = Vec::new();
        let mut pipe_names = Vec::new();
        for m in 0..self.mons as usize {
            if m != self.mon {
                continue;
            }
            let part = self.parts[m].len() + 1;
            let file = Path::new(&self.ini.out_dir).join(format!("screen_{}_m{}_part{}.{}", self.stamp, m + 1, part, ext));
            let mut a: Vec<String> = vec!["-hide_banner".into(), "-y".into(), "-f".into(), "lavfi".into(), "-i".into(), format!("ddagrab=framerate={}:output_idx={}", self.ini.fps, m)];
            if use_audio {
                let seq = PIPE_SEQ.fetch_add(1, Ordering::Relaxed);
                let pname = format!(r"\\.\pipe\dw_rec_{}_{}_{}", std::process::id(), seq, m);
                match create_out_pipe(&pname) {
                    Ok(h) => {
                        pipe_handles.push(h);
                        pipe_names.push(pname.clone());
                        a.extend(["-f".into(), "f32le".into(), "-ar".into(), OUT_RATE.to_string(), "-ac".into(), "2".into(), "-i".into(), pname]);
                    }
                    Err(e) => {
                        // закриваємо вже створені канали
                        for rh in pipe_handles {
                            unsafe {
                                let _ = windows::Win32::Foundation::CloseHandle(windows::Win32::Foundation::HANDLE(rh as *mut core::ffi::c_void));
                            }
                        }
                        return Err(e);
                    }
                }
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
            if use_audio {
                a.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "160k".into()]);
            }
            a.push(file.to_string_lossy().into_owned());
            let mut c = match Command::new(&ff).args(&a).creation_flags(NO_WINDOW).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn() {
                Ok(c) => c,
                Err(e) => {
                    for rh in pipe_handles {
                        unsafe {
                            let _ = windows::Win32::Foundation::CloseHandle(windows::Win32::Foundation::HANDLE(rh as *mut core::ffi::c_void));
                        }
                    }
                    return Err(e.to_string());
                }
            };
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
        if !pipe_handles.is_empty() {
            self.audio_sess = Some(start_audio_session(pipe_handles, pipe_names, self.ctrl.clone(), self.ini.mic_name.clone()));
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
            if m == self.mon {
                let ext = if self.ini.mkv { "mkv" } else { "mp4" };
                self.finals.push(Path::new(&self.ini.out_dir).join(format!("screen_{}_m{}.{}", self.stamp, m + 1, ext)));
            }
        }
        self.acc = Duration::ZERO;
        self.audio_active = self.mic || self.sys;
        match self.spawn_all() {
            Ok(()) => {
                self.since = Some(Instant::now());
                self.st = St::Rec;
            }
            Err(e) => {
                self.msg = e;
                self.msg_bad = true;
                self.audio_active = false;
                self.stop_procs();
            }
        }
    }

    /// зупиняє поточні процеси ffmpeg і аудіомікшер у фоні (не блокує віджет)
    fn stop_procs(&mut self) {
        let procs = std::mem::take(&mut self.procs);
        let sess = self.audio_sess.take();
        if procs.is_empty() && sess.is_none() {
            return;
        }
        self.pending.push(std::thread::spawn(move || {
            // спершу зупиняємо ffmpeg через «q» (мікшер продовжує подавати звук, тож ffmpeg не зависає на читанні каналу)
            let hs: Vec<JoinHandle<()>> = procs.into_iter().map(|p| std::thread::spawn(move || finish(p))).collect();
            for h in hs {
                let _ = h.join();
            }
            if let Some(s) = sess {
                s.shutdown();
            }
        }));
    }

    fn pause(&mut self) {
        self.acc = self.elapsed();
        self.since = None;
        self.stop_procs();
        self.st = St::Paused;
    }

    fn resume(&mut self) {
        match self.spawn_all() {
            Ok(()) => {
                self.msg.clear();
                self.msg_bad = false;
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
        self.stop_procs();
        self.st = St::Finishing;
        self.audio_active = false;
        let (ff, pending, parts, finals) = (self.ff.clone(), std::mem::take(&mut self.pending), self.parts.iter().filter(|p| !p.is_empty()).cloned().collect::<Vec<_>>(), self.finals.clone());
        self.saved = Arc::new(AtomicBool::new(false));
        let saved = self.saved.clone();
        env.spawn("rec|done", move || {
            struct Done(Arc<AtomicBool>);
            impl Drop for Done {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::SeqCst);
                }
            }
            let _done = Done(saved);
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

    /// Кнопка після запису: відкрити відео у типовому плеєрі (тоді кнопка зникає), скопіювати повний шлях (кнопка лишається) або те й те
    fn use_last(&mut self, mode: usize) {
        let Some(f) = self.last_file.clone().filter(|f| f.is_file()) else {
            self.last_file = None;
            self.msg = "Файл уже не існує".into();
            self.msg_bad = true;
            return;
        };
        let copied = mode == 0 || crate::shell::copy_text(&f.to_string_lossy());
        self.msg_bad = !copied;
        self.msg = match (mode, copied) {
            (0, _) => String::new(),
            (_, true) => "Шлях скопійовано".into(),
            _ => "Буфер обміну зайнятий".into(),
        };
        if mode != 1 {
            crate::shell::open_path(&f);
            if copied {
                self.last_file = None;
            }
        }
    }

    fn open_dir(&self) {
        let _ = std::fs::create_dir_all(&self.ini.out_dir);
        let _ = Command::new("explorer.exe").arg(&self.ini.out_dir).spawn();
    }

    fn can_audio(&self) -> bool {
        self.st == St::Idle || (matches!(self.st, St::Rec | St::Paused) && self.audio_active)
    }
}

fn db_level(raw: f32) -> f32 {
    if raw > 0.002 {
        ((20.0 * raw.log10() + 54.0) / 54.0).clamp(0.0, 1.0)
    } else {
        0.0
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
    fn busy(&self) -> bool {
        self.st != St::Idle
    }
    fn shutdown(&mut self, env: &Env) {
        if matches!(self.st, St::Rec | St::Paused) {
            self.stop(env);
        }
        let t = Instant::now();
        while !self.saved.load(Ordering::SeqCst) && t.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    fn refresh(&mut self) {
        self.last_check = 0;
    }
    fn dirty(&mut self) -> bool {
        let allow = self.ff.is_some() && self.st != St::Finishing && self.can_audio();
        let om = allow && self.mic;
        let os = allow && self.sys;
        self.want_mic.store(om, Ordering::Relaxed);
        self.want_sys.store(os, Ordering::Relaxed);
        let fm = if om { db_level((self.mic_lvl.load(Ordering::Relaxed) as f32 / 1000.0) * (self.mic_vol as f32 / 100.0)) } else { 0.0 };
        let fs = if os { db_level((self.sys_lvl.load(Ordering::Relaxed) as f32 / 1000.0) * (self.sys_vol as f32 / 100.0)) } else { 0.0 };
        self.shown_mic = if !om { 0.0 } else if fm > self.shown_mic { fm } else { (self.shown_mic - 0.05).max(fm) };
        self.shown_sys = if !os { 0.0 } else if fs > self.shown_sys { fs } else { (self.shown_sys - 0.05).max(fs) };
        let qm = (self.shown_mic * 24.0).round() as i32;
        let qs = (self.shown_sys * 24.0).round() as i32;
        (qm != self.drawn_qm || qs != self.drawn_qs) && self.last_q.elapsed() >= Duration::from_millis(80)
    }
    fn sleep(&mut self) {
        if let Some(m) = self.meter.take() {
            m.store(false, Ordering::Relaxed);
        }
    }
    fn tick(&mut self, env: &mut Env) {
        if self.meter.is_none() && self.ff.is_some() {
            let run = Arc::new(AtomicBool::new(true));
            let (wm, ws, ml, sl, mn, r) = (self.want_mic.clone(), self.want_sys.clone(), self.mic_lvl.clone(), self.sys_lvl.clone(), self.ini.mic_name.clone(), run.clone());
            std::thread::spawn(move || meter_thread(wm, ws, ml, sl, mn, r));
            self.meter = Some(run);
        }
        // ffmpeg міг з'явитися/зникнути в PATH
        if self.st == St::Idle && (env.tick >= self.last_check + 60 || self.last_check == 0) {
            self.last_check = env.tick.max(1);
            self.ff = find_ffmpeg();
            self.mons = monitor_count();
            if self.mon >= self.mons as usize {
                self.mon = 0;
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
                // ffmpeg упав сам: його власна причина корисніша за «файл не створено»
                if !self.msg_bad {
                    self.msg = e;
                }
                self.msg_bad = true;
                env.toast.push(("Запис не вдався".into(), self.msg.clone()));
            }
        }
        env.log(&format!("rec: {}", self.msg));
    }
    fn slider_range(&self, id: i32) -> Option<(i32, i32)> {
        if (400..=450).contains(&id) {
            Some((400, 450))
        } else if (500..=550).contains(&id) {
            Some((500, 550))
        } else {
            None
        }
    }
    fn drag_end(&mut self, env: &mut Env) {
        self.save_audio(env);
    }
    fn wheel(&mut self, delta: i32, env: &mut Env) {
        if !self.can_audio() {
            return;
        }
        let step = if delta > 0 { 5i32 } else { -5i32 };
        match self.hov_ch {
            Some(0) => {
                self.mic_vol = (self.mic_vol as i32 + step).clamp(0, 100) as u32;
                if self.mic_vol > 0 && !self.mic {
                    self.mic = true;
                }
                self.sync_ctrl();
                self.save_audio(env);
            }
            Some(1) => {
                self.sys_vol = (self.sys_vol as i32 + step).clamp(0, 100) as u32;
                if self.sys_vol > 0 && !self.sys {
                    self.sys = true;
                }
                self.sync_ctrl();
                self.save_audio(env);
            }
            _ => {}
        }
    }
    fn click(&mut self, id: i32, env: &mut Env) {
        match id {
            300 if self.st == St::Idle => self.start(),
            301 => match self.st {
                St::Rec => self.pause(),
                St::Paused => self.resume(),
                _ => {}
            },
            302 if matches!(self.st, St::Rec | St::Paused) => {
                self.msg.clear(); // невдале продовження після паузи не робить збережений запис невдалим
                self.msg_bad = false;
                self.stop(env);
            }
            303 if self.can_audio() => {
                self.mic = !self.mic;
                self.sync_ctrl();
                self.save_audio(env);
            }
            306 if self.can_audio() => {
                self.sys = !self.sys;
                self.sync_ctrl();
                self.save_audio(env);
            }
            400..=450 if self.can_audio() => {
                self.mic_vol = ((id - 400) * 2) as u32;
                if self.mic_vol > 0 && !self.mic {
                    self.mic = true;
                }
                self.sync_ctrl();
            }
            500..=550 if self.can_audio() => {
                self.sys_vol = ((id - 500) * 2) as u32;
                if self.sys_vol > 0 && !self.sys {
                    self.sys = true;
                }
                self.sync_ctrl();
            }
            304 if self.st == St::Idle => self.use_last(button_mode(&env.cfg)),
            305 if self.st == St::Idle => self.open_dir(),
            10..=19 if self.st == St::Idle => {
                let i = (id - 10) as usize;
                if i < self.mons as usize {
                    self.mon = i;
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
            St::Paused => ("#FFB547", if self.msg_bad { self.msg.clone() } else { "На паузі".to_string() }),
            St::Finishing => ("#47A8FF", "Зберігаю…".to_string()),
        };
        let txt = if secs >= 3600 { format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60) } else { format!("{:02}:{:02}", secs / 60, secs % 60) };
        let disp = T::new(24.0).light().c(col).center();
        let subc = if self.msg_bad && matches!(self.st, St::Idle | St::Paused) { "#FF8A80" } else { "#8FA3B5" };
        let subt = T::new(9.0).c(subc).op(0.85).center();
        let pill = T::new(9.5).semi();
        let y_disp = -2.0;
        let y_sub = y_disp + cv.line_h(&disp);
        let y_pill = y_sub + cv.line_h(&subt) + 6.0;
        let pill_h = cv.line_h(&pill) + 4.0;
        let y_meters = y_pill + (pill_h + 8.0) - 1.0;
        let row_h = 16.0;
        let y_btn = y_meters + row_h * 2.0 + 3.0;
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
        // один рядок піктограм: монітори + мікрофон + системний звук (Meet/Zoom/браузер)
        let idle = self.st == St::Idle;
        let can_a = self.can_audio();
        let ph = pill_h + 4.0;
        let gi = T::new(12.0).mdl();
        let dig = T::new(10.5).semi();
        let mut items: Vec<(&str, String, i32, bool, bool)> = vec![];
        for m in 0..self.mons.min(4) as i32 {
            items.push(("\u{E7F4}", format!("{}", m + 1), 10 + m, m as usize == self.mon, idle));
        }
        items.push(("\u{E720}", String::new(), 303, self.mic && can_a, can_a));
        items.push(("\u{E767}", String::new(), 306, self.sys && can_a, can_a));
        let widths: Vec<f32> = items.iter().map(|(g, d, _, _, _)| cv.width(&gi, g) + if d.is_empty() { 0.0 } else { 4.0 + cv.width(&dig, d) } + 16.0).collect();
        let total_w: f32 = widths.iter().sum::<f32>() + 4.0 * (items.len() as f32 - 1.0);
        let mut x = (w - total_w) / 2.0;
        for (i, (g, d, id, on, active)) in items.iter().enumerate() {
            let hov = *active && cv.hov(*id);
            let bg = if *on { if hov { "#A63A92F0" } else { "#8C2F7FD6" } } else if hov { "#38FFFFFF" } else { "#1AFFFFFF" };
            cv.rect(x, y_pill, widths[i], ph, ph / 2.0, hex(bg));
            let tc = if !*active { "#7F8B97" } else if *on { "#FFFFFF" } else { "#AEBDCA" };
            let gt = gi.clone().c(tc);
            let mut tx = x + 8.0;
            cv.text(&gt, g, tx, y_pill + (ph - cv.line_h(&gt)) / 2.0, widths[i]);
            if !d.is_empty() {
                tx += cv.width(&gi, g) + 4.0;
                let dt = dig.clone().c(tc);
                cv.text(&dt, d, tx, y_pill + (ph - cv.line_h(&dt)) / 2.0, widths[i]);
            }
            if *active {
                cv.hit(x, y_pill, widths[i], ph, *id);
            }
            x += widths[i] + 4.0;
        }
        // два канали мікшера: мікрофон і системний звук (живий VU-індикатор + повзунок гучності 0..100%)
        self.drawn_qm = (self.shown_mic * 24.0).round() as i32;
        self.drawn_qs = (self.shown_sys * 24.0).round() as i32;
        self.last_q = Instant::now();
        self.hov_ch = None;
        let ic_t = T::new(10.5).mdl();
        let pct_t = T::new(8.5).right();
        let rows: [(u8, &str, i32, i32, bool, u32, f32); 2] = [
            (0, "\u{E720}", 303, 400, self.mic && can_a, self.mic_vol, self.shown_mic),
            (1, "\u{E767}", 306, 500, self.sys && can_a, self.sys_vol, self.shown_sys),
        ];
        let (icon_w, pct_w) = (15.0f32, 30.0f32);
        let track_x = icon_w + 3.0;
        let track_w = (w - track_x - pct_w - 4.0).max(40.0);
        let seg = track_w / 51.0;
        for (ch, glyph, tog_id, base_id, on, vol, shown) in rows {
            let ry = y_meters + ch as f32 * row_h;
            let bar_y = ry + (row_h - 5.0) / 2.0;
            let hov_row = can_a && (cv.hov(tog_id) || (0..=50).any(|k| cv.hov(base_id + k)));
            if hov_row {
                self.hov_ch = Some(ch);
            }
            // значок каналу ліворуч (клік теж перемикає вкл/викл)
            let it = ic_t.clone().c(if !can_a { "#607080" } else if on { "#D5E4F2" } else { "#6E8091" });
            cv.text(&it, glyph, 1.0, ry + (row_h - cv.line_h(&it)) / 2.0, icon_w);
            if can_a {
                cv.hit(0.0, ry, icon_w + 2.0, row_h, tog_id);
            }
            // доріжка повзунка
            let vf = vol as f32 / 100.0;
            let vx = track_x + track_w * vf;
            cv.rect(track_x, bar_y, track_w, 5.0, 2.5, hex("#20FFFFFF"));
            if vf > 0.0 {
                let tint = if on { "#3847A8FF" } else { "#18FFFFFF" };
                cv.rect(track_x, bar_y, (track_w * vf).max(4.0), 5.0, 2.5, hex(tint));
            }
            if on && shown > 0.01 {
                let c = if shown > 0.92 { "#FF5A4D" } else if shown > 0.75 { "#FFB547" } else { "#47C97A" };
                cv.rect(track_x, bar_y, (track_w * shown).max(4.0), 5.0, 2.5, hex(c));
            }
            // бігунок (кружок)
            let tr = if hov_row { 5.2 } else { 4.2 };
            let tc = if !can_a { "#607080" } else if on { "#FFFFFF" } else { "#8596A6" };
            cv.circle(vx, bar_y + 2.5, tr, hex(tc));
            cv.circle_line(vx, bar_y + 2.5, tr, hex("#70000000"), 1.0);
            if can_a {
                for k in 0..=50 {
                    cv.hit(track_x + k as f32 * seg, ry, seg + 0.5, row_h, base_id + k);
                }
            }
            // відсоток праворуч
            let pt = pct_t.clone().c(if on { "#A9BCCF" } else { "#6A7C8E" });
            let plab = if on { format!("{vol}%") } else { "вимк".into() };
            cv.text(&pt, &plab, track_x + track_w + 4.0, ry + (row_h - cv.line_h(&pt)) / 2.0, pct_w);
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
            let light = std::mem::replace(&mut cv.recolor, false); // біла крапка на червоному в обох темах
            cv.rect(x + rec_w / 2.0 - 5.0, by + btn_h / 2.0 - 5.0, 10.0, 10.0, 5.0, hex("#FFFFFFFF"));
            cv.recolor = light;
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
                    side(if button_mode(&env.cfg) == 1 { "\u{E8C8}" } else { "\u{E714}" }, 304, x + rec_w + 6.0, cv);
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
