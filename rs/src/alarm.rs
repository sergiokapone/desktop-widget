// Сигнал таймера: гучний довгий гудок (власний WAV у пам'яті), жіночий голос SAPI («Час вийшов») або свій .wav.
// config.json: "timerSound": "beep" | "voice" | "off" | "шлях\\до\\файлу.wav";  "timerVoice": частина назви/id голосу (напр. "Irina", "Polina");
// "timerSay": текст для голосу (типово "Час вийшов"); "timerSeconds": тривалість гудка 2..30 (типово 8)
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::PCWSTR;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_FILENAME, SND_MEMORY, SND_NODEFAULT, SND_PURGE};
use windows::Win32::Media::Speech::{IEnumSpObjectTokens, ISpObjectToken, ISpObjectTokenCategory, ISpVoice, SpObjectTokenCategory, SpVoice};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED};

static STOP: AtomicBool = AtomicBool::new(false);

/// WAV 22050 Гц моно 16 біт: чергування двох тонів із запасом амплітуди (обрізання робить звук різким і гучним)
fn make_wav(seconds: u32) -> Vec<u8> {
    let rate = 22050u32;
    let total = (rate * seconds) as usize;
    let mut pcm: Vec<i16> = Vec::with_capacity(total);
    let (on, off) = ((rate as f32 * 0.22) as usize, (rate as f32 * 0.12) as usize);
    let mut k = 0usize;
    while pcm.len() < total {
        let f = if k % 2 == 0 { 988.0f32 } else { 1319.0f32 };
        for i in 0..on {
            let t = i as f32 / rate as f32;
            let fade = ((i.min(on - i) as f32) / 120.0).min(1.0); // короткі фронти без клацання
            let v = (t * f * std::f32::consts::TAU).sin() * 1.6 * fade;
            pcm.push((v.clamp(-1.0, 1.0) * 32000.0) as i16);
        }
        pcm.extend(std::iter::repeat(0).take(off));
        k += 1;
    }
    pcm.truncate(total);
    let data_len = (pcm.len() * 2) as u32;
    let mut w = Vec::with_capacity(44 + data_len as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data_len).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&(rate * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data_len.to_le_bytes());
    for s in pcm {
        w.extend_from_slice(&s.to_le_bytes());
    }
    w
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Запускає сигнал за налаштуванням; не блокує. file - готовий запис для режиму voice (sounds\\*.wav поруч із config.json):
/// якщо він є, грає він, а не голос Windows
pub fn play(mode: &str, voice: &str, say: &str, seconds: u32, file: &std::path::Path) {
    STOP.store(false, Ordering::SeqCst);
    match mode.to_lowercase().as_str() {
        "off" | "none" | "" => {}
        "voice" => {
            let p = wide(&file.to_string_lossy());
            if file.is_file() && unsafe { PlaySoundW(PCWSTR(p.as_ptr()), None, SND_FILENAME | SND_ASYNC | SND_NODEFAULT).as_bool() } {
                return;
            }
            let (voice, say) = (voice.to_string(), say.to_string());
            std::thread::spawn(move || speak(&voice, &say));
        }
        "beep" => beep(seconds),
        _ => unsafe {
            // свій файл
            let p = wide(mode);
            if !PlaySoundW(PCWSTR(p.as_ptr()), None, SND_FILENAME | SND_ASYNC | SND_NODEFAULT).as_bool() {
                beep(seconds);
            }
        },
    }
}

fn beep(seconds: u32) {
    // буфер має жити, поки грає звук: віддаємо його «назавжди» (≈ 350 КБ на один сигнал)
    let leaked: &'static [u8] = Box::leak(make_wav(seconds.clamp(2, 30)).into_boxed_slice());
    unsafe {
        let _ = PlaySoundW(PCWSTR(leaked.as_ptr() as *const u16), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

/// Зупиняє сигнал (натиснули стоп/скинули)
pub fn stop() {
    STOP.store(true, Ordering::SeqCst);
    unsafe {
        let _ = PlaySoundW(PCWSTR::null(), None, SND_PURGE);
    }
}

unsafe fn token_text(t: &ISpObjectToken) -> String {
    let mut s = String::new();
    if let Ok(id) = t.GetId() {
        s.push_str(&id.to_string().unwrap_or_default());
        CoTaskMemFree(Some(id.0 as *const _));
    }
    if let Ok(n) = t.GetStringValue(PCWSTR::null()) {
        s.push(' ');
        s.push_str(&n.to_string().unwrap_or_default());
        CoTaskMemFree(Some(n.0 as *const _));
    }
    s.to_lowercase()
}

/// Голос: за частиною назви з "timerVoice"; якщо порожньо - український (uk-UA), інакше голос Windows за замовчуванням
unsafe fn find_voice(want: &str) -> Option<ISpObjectToken> {
    let cat: ISpObjectTokenCategory = CoCreateInstance(&SpObjectTokenCategory, None, CLSCTX_ALL).ok()?;
    let id = wide("HKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Speech\\Voices");
    cat.SetId(PCWSTR(id.as_ptr()), false).ok()?;
    let en: IEnumSpObjectTokens = cat.EnumTokens(PCWSTR::null(), PCWSTR::null()).ok()?;
    let mut n = 0u32;
    en.GetCount(&mut n).ok()?;
    let want = want.trim().to_lowercase();
    for i in 0..n {
        let Ok(t) = en.Item(i) else { continue };
        let txt = token_text(&t);
        let hit = if want.is_empty() { txt.contains("ukua") || txt.contains("uk-ua") || txt.contains("polina") } else { txt.contains(&want) };
        if hit {
            return Some(t);
        }
    }
    None
}

fn speak(voice: &str, say: &str) {
    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return;
        }
        if let Ok(v) = CoCreateInstance::<_, ISpVoice>(&SpVoice, None, CLSCTX_ALL) {
            if let Some(t) = find_voice(voice) {
                let _ = v.SetVoice(&t);
            }
            let _ = v.SetVolume(100);
            let text = wide(say);
            for i in 0..3 {
                if STOP.load(Ordering::SeqCst) {
                    break;
                }
                let _ = v.Speak(PCWSTR(text.as_ptr()), 0, None);
                if i < 2 {
                    std::thread::sleep(std::time::Duration::from_millis(900));
                }
            }
        }
        CoUninitialize();
    }
}
