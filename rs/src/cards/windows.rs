// Відкриті вікна (як на панелі завдань): або сітка значків, або знімок одного вікна на всю картку.
// ‹ › і колесо гортають, клік по вікну виводить його на передній план, клік по заголовку перемикає вигляд (windowsView).
use crate::card::*;
use crate::gfx::*;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tiny_skia::Pixmap;
use windows::core::{BOOL, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const COLS: usize = 4;
const ROWS: usize = 2;
const ID_WIN: i32 = 100; // + індекс вікна
const ICON_PX: i32 = 48;
const SHOT_STUCK_SEC: u64 = 8;

#[derive(Clone, PartialEq, Debug)]
struct Win {
    h: isize,
    title: String,
    min: bool,
}

/// Готове з фонових потоків: значки й знімки за HWND (None - отримати не вдалося)
#[derive(Default)]
struct Pics {
    icons: HashMap<isize, Option<Pixmap>>,
    shots: HashMap<isize, Pixmap>,
}

pub struct Windows {
    wins: Vec<Win>,
    active: isize,
    preview: bool,
    page: usize,
    cur: isize, // вікно, показане в режимі перегляду
    pics: Arc<Mutex<Pics>>,
    icons_busy: bool,
    asked: HashSet<isize>, // для яких вікон значок уже запитано
    shot_busy: Option<(isize, Instant)>,
    shot_at: Option<(isize, Instant)>,
    no_shot: HashSet<isize>, // вікна, на яких знімок завис: більше не чіпаємо
    area: (f32, f32),        // розмір місця під знімок, пікселі екрана
    center: (f32, f32),      // центр картки у вікні віджета, пікселі
}

fn hwnd(h: isize) -> HWND {
    HWND(h as *mut core::ffi::c_void)
}

/// Заголовок без невидимих знаків, емодзі та символів-значків, яких немає у шрифті
fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() && !matches!(*c as u32, 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0x2300..=0x2BFF | 0xFE00..=0xFE0F | 0xFEFF | 0x10000..)).collect::<String>().trim().to_string()
}

/// Старі вікна лишаються на своїх місцях, нові - в кінець: значки не стрибають, коли міняється активне вікно
fn merge(old: &[Win], mut now: Vec<Win>) -> Vec<Win> {
    let mut out = Vec::with_capacity(now.len());
    for o in old {
        if let Some(i) = now.iter().position(|n| n.h == o.h) {
            out.push(now.remove(i));
        }
    }
    out.extend(now);
    out
}

fn step(i: usize, d: i32, n: usize) -> usize {
    if n == 0 { 0 } else { (i as i32 + d).rem_euclid(n as i32) as usize }
}

/// Вікна за правилами панелі завдань: видимі, не приховані DWM (інший робочий стіл, призупинені застосунки), без власника або з WS_EX_APPWINDOW
fn list() -> Vec<Win> {
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> BOOL {
        let v = &mut *(lp.0 as *mut Vec<Win>);
        if !IsWindowVisible(h).as_bool() {
            return BOOL(1);
        }
        let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        let app = ex & WS_EX_APPWINDOW.0 != 0;
        let owned = GetWindow(h, GW_OWNER).map_or(false, |o| !o.is_invalid());
        if !app && (owned || ex & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) != 0) {
            return BOOL(1);
        }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut _, 4);
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if cloaked != 0 || pid == std::process::id() || matches!(crate::shell::class_of(h).as_str(), "Progman" | "WorkerW") {
            return BOOL(1);
        }
        let mut buf = [0u16; 512];
        let n = GetWindowTextW(h, &mut buf) as usize;
        let title = clean(&String::from_utf16_lossy(&buf[..n]));
        if !title.is_empty() {
            v.push(Win { h: h.0 as isize, title, min: IsIconic(h).as_bool() });
        }
        BOOL(1)
    }
    let mut v: Vec<Win> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

/// 32-бітний DIB (рядки згори вниз) у власному DC; звільняється сам
struct Dib {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    len: usize,
}

fn bmi(w: i32, h: i32) -> BITMAPINFO {
    let mut bi = BITMAPINFO::default();
    bi.bmiHeader = BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() };
    bi
}

impl Dib {
    fn new(w: i32, h: i32) -> Option<Dib> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            let mut bits = std::ptr::null_mut();
            match CreateDIBSection(Some(dc), &bmi(w, h), DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(bmp) if !bits.is_null() => {
                    let old = SelectObject(dc, bmp.into());
                    Some(Dib { dc, bmp, old, bits: bits as *mut u8, len: (w * h * 4) as usize })
                }
                _ => {
                    let _ = DeleteDC(dc);
                    None
                }
            }
        }
    }
    fn data(&mut self) -> &mut [u8] {
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, self.len)
        }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// HICON -> Pixmap. Малюємо на чорному й на білому: з різниці виходить прозорість і для старих значків із маскою
fn icon_pixmap(ic: HICON) -> Option<Pixmap> {
    let on = |bg: u8| -> Option<Vec<u8>> {
        let mut d = Dib::new(ICON_PX, ICON_PX)?;
        d.data().fill(bg);
        unsafe { DrawIconEx(d.dc, 0, 0, ic, ICON_PX, ICON_PX, 0, None, DI_NORMAL).ok()? };
        Some(d.data().to_vec())
    };
    let (b, w) = (on(0)?, on(255)?);
    from_black_white(&b, &w, ICON_PX as u32)
}

fn from_black_white(b: &[u8], w: &[u8], px: u32) -> Option<Pixmap> {
    let mut pm = Pixmap::new(px, px)?;
    let mut any = false;
    for ((o, b), w) in pm.data_mut().chunks_exact_mut(4).zip(b.chunks_exact(4)).zip(w.chunks_exact(4)) {
        let a = 255 - (0..3).map(|i| w[i].saturating_sub(b[i])).min().unwrap_or(0);
        any |= a > 0;
        o.copy_from_slice(&[b[2].min(a), b[1].min(a), b[0].min(a), a]);
    }
    any.then_some(pm)
}

/// Значок застосунку з Microsoft Store: вікно належить ApplicationFrameHost, тож питаємо оболонку за AUMID вікна
unsafe fn store_icon(h: HWND) -> Option<Pixmap> {
    use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
    use windows::Win32::System::Com::{CoTaskMemFree, StructuredStorage::PropVariantToStringAlloc};
    use windows::Win32::UI::Shell::{PropertiesSystem::*, *};
    let st: IPropertyStore = SHGetPropertyStoreForWindow(h).ok()?;
    let p = PropVariantToStringAlloc(&st.GetValue(&PKEY_AppUserModel_ID).ok()?).ok()?;
    let id = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0 as *const _));
    if id.is_empty() {
        return None;
    }
    let path = crate::shell::wide(&format!("shell:AppsFolder\\{id}"));
    let f: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None).ok()?;
    let bmp = f.GetImage(SIZE { cx: ICON_PX, cy: ICON_PX }, SIIGBF_ICONONLY).ok()?;
    let mut buf = vec![0u8; (ICON_PX * ICON_PX * 4) as usize];
    let dc = GetDC(None);
    let n = GetDIBits(dc, bmp, 0, ICON_PX as u32, Some(buf.as_mut_ptr() as *mut _), &mut bmi(ICON_PX, ICON_PX), DIB_RGB_COLORS);
    ReleaseDC(None, dc);
    let _ = DeleteObject(bmp.into());
    if n == 0 || buf.chunks_exact(4).all(|p| p[3] == 0) {
        return None;
    }
    let mut pm = Pixmap::new(ICON_PX as u32, ICON_PX as u32)?;
    for (o, b) in pm.data_mut().chunks_exact_mut(4).zip(buf.chunks_exact(4)) {
        o.copy_from_slice(&[b[2].min(b[3]), b[1].min(b[3]), b[0].min(b[3]), b[3]]);
    }
    Some(pm)
}

unsafe fn exe_icon(h: HWND) -> Option<Pixmap> {
    use windows::Win32::System::Threading::*;
    use windows::Win32::UI::Shell::*;
    let mut pid = 0u32;
    GetWindowThreadProcessId(h, Some(&mut pid));
    let ph = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32 - 1;
    let ok = QueryFullProcessImageNameW(ph, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len).is_ok();
    let _ = CloseHandle(ph);
    let mut fi = SHFILEINFOW::default();
    if !ok || SHGetFileInfoW(PCWSTR(path.as_ptr()), Default::default(), Some(&mut fi), std::mem::size_of::<SHFILEINFOW>() as u32, SHGFI_ICON | SHGFI_LARGEICON) == 0 || fi.hIcon.is_invalid() {
        return None;
    }
    let pm = icon_pixmap(fi.hIcon);
    let _ = DestroyIcon(fi.hIcon);
    pm
}

/// Значок вікна: Store-застосунок -> сам значок вікна (WM_GETICON, клас) -> значок exe
fn load_icon(h: HWND) -> Option<Pixmap> {
    unsafe {
        if crate::shell::class_of(h) == "ApplicationFrameWindow" {
            if let Some(p) = store_icon(h) {
                return Some(p);
            }
        }
        let ask = |kind: usize| {
            let mut r = 0usize;
            SendMessageTimeoutW(h, WM_GETICON, WPARAM(kind), LPARAM(0), SMTO_ABORTIFHUNG, 300, Some(&mut r));
            r
        };
        // спершу великі: 1 = ICON_BIG, 2 = ICON_SMALL2, 0 = ICON_SMALL
        let tries: [&dyn Fn() -> usize; 5] = [&|| ask(1), &|| GetClassLongPtrW(h, GCLP_HICON), &|| ask(2), &|| ask(0), &|| GetClassLongPtrW(h, GCLP_HICONSM)];
        for t in tries {
            let r = t();
            if r != 0 {
                if let Some(p) = icon_pixmap(HICON(r as *mut _)) {
                    return Some(p);
                }
            }
        }
        exe_icon(h)
    }
}

/// Зменшення усередненням (BGRA -> RGBA); source - ділянка (x, y, w, h) картинки з рядком завширшки stride пікселів
fn shrink(src: &[u8], stride: usize, (x0, y0, w, h): (usize, usize, usize, usize), tw: usize, th: usize) -> Option<Pixmap> {
    let mut pm = Pixmap::new(tw as u32, th as u32)?;
    let d = pm.data_mut();
    for ty in 0..th {
        let (sy0, sy1) = (ty * h / th, ((ty + 1) * h / th).max(ty * h / th + 1));
        for tx in 0..tw {
            let (sx0, sx1) = (tx * w / tw, ((tx + 1) * w / tw).max(tx * w / tw + 1));
            let mut s = [0u32; 3];
            for y in sy0..sy1 {
                let o = ((y0 + y) * stride + x0 + sx0) * 4;
                for p in src[o..o + (sx1 - sx0) * 4].chunks_exact(4) {
                    s[0] += p[2] as u32;
                    s[1] += p[1] as u32;
                    s[2] += p[0] as u32;
                }
            }
            let n = ((sy1 - sy0) * (sx1 - sx0)) as u32;
            let o = (ty * tw + tx) * 4;
            d[o..o + 4].copy_from_slice(&[(s[0] / n) as u8, (s[1] / n) as u8, (s[2] / n) as u8, 255]);
        }
    }
    Some(pm)
}

/// Знімок вікна (навіть перекритого іншими), вписаний у area пікселів
fn capture(h: HWND, area: (f32, f32)) -> Option<Pixmap> {
    use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
    unsafe {
        if IsIconic(h).as_bool() || IsHungAppWindow(h).as_bool() {
            return None;
        }
        let mut r = RECT::default();
        GetWindowRect(h, &mut r).ok()?;
        let (w, hh) = (r.right - r.left, r.bottom - r.top);
        if !(8..=16384).contains(&w) || !(8..=16384).contains(&hh) {
            return None;
        }
        // видима рамка без невидимих країв для зміни розміру (на знімку вони чорні)
        let mut f = r;
        let _ = DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut f as *mut RECT as *mut _, std::mem::size_of::<RECT>() as u32);
        let (x0, y0) = ((f.left - r.left).clamp(0, w - 1), (f.top - r.top).clamp(0, hh - 1));
        let (x1, y1) = ((f.right - r.left).clamp(x0 + 1, w), (f.bottom - r.top).clamp(y0 + 1, hh));
        let mut d = Dib::new(w, hh)?;
        if !PrintWindow(h, d.dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)).as_bool() {
            return None;
        }
        let (cw, ch) = ((x1 - x0) as f32, (y1 - y0) as f32);
        let k = (area.0 / cw).min(area.1 / ch).min(1.0);
        let (tw, th) = (((cw * k).round() as usize).max(1), ((ch * k).round() as usize).max(1));
        shrink(d.data(), w as usize, (x0 as usize, y0 as usize, cw as usize, ch as usize), tw, th)
    }
}

fn activate(h: isize) {
    std::thread::spawn(move || unsafe {
        let h = hwnd(h);
        if IsIconic(h).as_bool() {
            let _ = ShowWindowAsync(h, SW_RESTORE);
        }
        let _ = SetForegroundWindow(h);
    });
}

impl Windows {
    pub fn new() -> Windows {
        Windows {
            wins: vec![],
            active: 0,
            preview: false,
            page: 0,
            cur: 0,
            pics: Default::default(),
            icons_busy: false,
            asked: HashSet::new(),
            shot_busy: None,
            shot_at: None,
            no_shot: HashSet::new(),
            area: (0.0, 0.0),
            center: (0.0, 0.0),
        }
    }
    fn pages(&self) -> usize {
        self.wins.len().div_ceil(COLS * ROWS).max(1)
    }
    fn cur_idx(&self) -> usize {
        self.wins.iter().position(|w| w.h == self.cur).unwrap_or(0)
    }
    fn mv(&mut self, d: i32, env: &Env) {
        if self.preview {
            if let Some(w) = self.wins.get(step(self.cur_idx(), d, self.wins.len())) {
                self.cur = w.h;
            }
            self.shoot(env);
        } else {
            self.page = step(self.page, d, self.pages());
        }
    }
    fn scan(&mut self) {
        let old = self.cur_idx();
        self.wins = merge(&self.wins, list());
        self.active = unsafe { GetAncestor(GetForegroundWindow(), GA_ROOTOWNER).0 as isize };
        self.page = self.page.min(self.pages() - 1);
        if !self.wins.iter().any(|w| w.h == self.cur) {
            // показане вікно закрили: беремо сусіднє; на старті - активне
            let first = self.wins.iter().find(|w| self.cur == 0 && w.h == self.active);
            self.cur = first.or(self.wins.get(old.min(self.wins.len().saturating_sub(1)))).map_or(0, |w| w.h);
        }
        let alive: HashSet<isize> = self.wins.iter().map(|w| w.h).collect();
        self.asked.retain(|h| alive.contains(h));
        self.no_shot.retain(|h| alive.contains(h));
        if let Ok(mut p) = self.pics.lock() {
            p.icons.retain(|h, _| alive.contains(h));
            p.shots.retain(|h, _| alive.contains(h));
        }
    }
    fn load_icons(&mut self, env: &Env) {
        let need: Vec<isize> = self.wins.iter().map(|w| w.h).filter(|h| !self.asked.contains(h)).collect();
        if self.icons_busy || need.is_empty() {
            return;
        }
        self.icons_busy = true;
        self.asked.extend(&need);
        let pics = self.pics.clone();
        env.spawn("windows|icons", move || {
            unsafe {
                use windows::Win32::System::Com::*;
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            }
            for h in need {
                let ic = load_icon(hwnd(h));
                if let Ok(mut p) = pics.lock() {
                    p.icons.insert(h, ic);
                }
            }
            unsafe { windows::Win32::System::Com::CoUninitialize() };
            Ok(String::new())
        });
    }
    /// Картку закрито іншими вікнами на всіх моніторах (дзеркала - окремі вікна з тією самою картинкою): знімки не потрібні
    fn covered(&self) -> bool {
        unsafe {
            let mut prev = None;
            let mut any = false;
            while let Ok(h) = FindWindowExW(None, prev, windows::core::w!("DesktopWidgetRs"), PCWSTR::null()) {
                prev = Some(h);
                let mut pid = 0u32;
                GetWindowThreadProcessId(h, Some(&mut pid));
                let mut r = RECT::default();
                if pid != std::process::id() || !IsWindowVisible(h).as_bool() || GetWindowRect(h, &mut r).is_err() {
                    continue;
                }
                any = true;
                if WindowFromPoint(POINT { x: r.left + self.center.0 as i32, y: r.top + self.center.1 as i32 }) == h {
                    return false;
                }
            }
            any // вікон верхнього рівня немає (pinToDesktop): перевірити нічим, знімаємо
        }
    }
    fn shoot(&mut self, env: &Env) {
        if let Some((h, t)) = self.shot_busy {
            if t.elapsed().as_secs() < SHOT_STUCK_SEC {
                return;
            }
            self.no_shot.insert(h);
            self.shot_busy = None;
        }
        let h = self.cur;
        if h == 0 || self.area.0 < 1.0 || self.no_shot.contains(&h) || self.wins.iter().any(|w| w.h == h && w.min) {
            return;
        }
        self.shot_busy = Some((h, Instant::now()));
        self.shot_at = Some((h, Instant::now()));
        let (pics, area) = (self.pics.clone(), self.area);
        env.spawn(&format!("windows|shot:{h}"), move || {
            if let Some(pm) = capture(hwnd(h), area) {
                if let Ok(mut p) = pics.lock() {
                    p.shots.insert(h, pm);
                }
            }
            Ok(String::new())
        });
    }
}

/// Значок у квадраті size; поки не завантажився або його немає - перша літера назви
fn draw_icon(cv: &mut Cv, ic: Option<&Pixmap>, title: &str, x: f32, y: f32, size: f32) {
    if let Some(p) = ic {
        cv.image(p, x, y, size, size, 0.0);
        return;
    }
    cv.rect(x, y, size, size, size * 0.2, hex("#30FFFFFF"));
    let t = T::new(size * 0.5).semi().center();
    let th = cv.line_h(&t);
    cv.text(&t, &title.chars().next().unwrap_or('?').to_uppercase().to_string(), x, y + (size - th) / 2.0, size);
}

impl Card for Windows {
    fn key(&self) -> String {
        "windows".into()
    }
    fn chrome(&self) -> Chrome {
        Chrome { pad: [6.0, 4.0, 6.0, 4.0], ..Default::default() }
    }
    fn sleep(&mut self) {
        self.wins.clear();
        self.asked.clear();
        self.cur = 0;
        if let Ok(mut p) = self.pics.lock() {
            *p = Pics::default();
        }
    }
    fn refresh(&mut self) {
        self.asked.clear();
        self.no_shot.clear();
        self.shot_at = None;
    }
    fn tick(&mut self, env: &mut Env) {
        self.preview = env.cfg.s("windowsView", "icons") == "preview";
        self.scan();
        self.load_icons(env);
        if self.preview {
            let every = env.cfg.f("windowsPreviewSeconds", 2.0).max(1.0);
            // тік раз на секунду: невеликий запас, щоб не пропускати через секунду
            let due = self.shot_at.map_or(true, |(h, t)| h != self.cur || t.elapsed().as_secs_f64() >= every - 0.2);
            if due && !self.covered() {
                self.shoot(env);
            }
        }
    }
    fn data(&mut self, sub: &str, _res: Result<String, String>, env: &mut Env) {
        if sub == "icons" {
            self.icons_busy = false;
        } else if let Some(h) = sub.strip_prefix("shot:").and_then(|x| x.parse::<isize>().ok()) {
            if self.shot_busy.map_or(false, |b| b.0 == h) {
                self.shot_busy = None;
            }
            // поки знімали, перегорнули на інше вікно
            if self.preview && h != self.cur && self.shot_at.map_or(true, |s| s.0 != self.cur) {
                self.shoot(env);
            }
        }
    }
    fn click(&mut self, id: i32, env: &mut Env) {
        match id {
            0 => self.mv(-1, env),
            1 => self.mv(1, env),
            2 => {
                self.preview = !self.preview;
                env.cfg.v["windowsView"] = serde_json::json!(if self.preview { "preview" } else { "icons" });
                crate::shell::save_cfg(env);
                env.cfg_saved = true;
                self.shot_at = None;
            }
            i if i >= ID_WIN => {
                if let Some(w) = self.wins.get((i - ID_WIN) as usize) {
                    activate(w.h);
                }
            }
            _ => {}
        }
    }
    fn wheel(&mut self, delta: i32, env: &mut Env) {
        self.mv(if delta > 0 { -1 } else { 1 }, env);
    }
    fn content(&mut self, cv: &mut Cv, w: f32, _env: &Env) -> f32 {
        let arrow = T::new(17.0).bold().c("#7FB4E8").center();
        let head_t = T::new(11.0).semi().center();
        let foot_t = T::new(9.5).c("#9FB6CC").trim();
        let head = (cv.line_h(&arrow) - 6.0).max(cv.line_h(&head_t)) + 2.0;
        let foot = cv.line_h(&foot_t) + 3.0;
        const CELL: f32 = 36.0;
        // висота однакова в обох виглядах і не залежить від кількості вікон: сусідні картки не стрибають
        let total = head + CELL * ROWS as f32 + foot;
        if cv.dry {
            return total;
        }
        let body = CELL * ROWS as f32 + (cv.fill_h - total).max(0.0);
        self.center = ((cv.ox + w / 2.0) * cv.s, (cv.oy + (head + body) / 2.0) * cv.s);
        self.area = (w * cv.s, body * cv.s);
        let n = self.wins.len();
        let (pos, of) = if self.preview { (self.cur_idx() + 1, n) } else { (self.page + 1, self.pages()) };
        if of > 1 {
            cv.text(&arrow, "‹", 0.0, -4.0, 24.0);
            cv.text(&arrow, "›", w - 24.0, -4.0, 24.0);
            cv.hit(0.0, 0.0, 24.0, head, 0);
            cv.hit(w - 24.0, 0.0, 24.0, head, 1);
        }
        let name = if self.preview { "Вікно" } else { "Вікна" };
        let label = if of > 1 { format!("{name} {pos}/{of}") } else { name.to_string() };
        let ht = if cv.hov(2) { head_t.clone().c("#7FB4E8") } else { head_t.clone() };
        cv.text(&ht, &label, 24.0, (head - 2.0 - cv.line_h(&head_t)) / 2.0, w - 48.0);
        cv.hit(24.0, 0.0, w - 48.0, head, 2);
        if n == 0 {
            cv.text(&foot_t.clone().center(), "Відкритих вікон немає", 0.0, head + (body - foot) / 2.0, w);
            return total;
        }
        let fy = head + body + 2.0;
        let pics = self.pics.clone();
        let Ok(pics) = pics.lock() else { return total };
        let icon = |h: isize| pics.icons.get(&h).and_then(|i| i.as_ref());
        if self.preview {
            let i = self.cur_idx();
            let win = &self.wins[i];
            let id = ID_WIN + i as i32;
            match pics.shots.get(&win.h) {
                Some(p) => {
                    let (iw, ih) = (p.width() as f32 / cv.s, p.height() as f32 / cv.s);
                    let k = (w / iw).min(body / ih).min(1.0);
                    let (iw, ih) = (iw * k, ih * k);
                    let (x, y) = ((w - iw) / 2.0, head + (body - ih) / 2.0);
                    cv.image(p, x, y, iw, ih, 4.0);
                    if win.min {
                        // останній знімок згорнутого вікна притемнено; плашка темна в обох темах
                        let light = std::mem::replace(&mut cv.recolor, false);
                        cv.rect(x, y, iw, ih, 4.0, hex("#A0101923"));
                        let t = T::new(9.5).center();
                        let th = cv.line_h(&t);
                        cv.text(&t, "згорнуто", 0.0, y + (ih - th) / 2.0, w);
                        cv.recolor = light;
                    }
                }
                None => {
                    cv.rect(0.0, head, w, body, 4.0, hex("#14FFFFFF"));
                    let y = head + (body - 48.0) / 2.0;
                    draw_icon(cv, icon(win.h), &win.title, (w - 32.0) / 2.0, y, 32.0);
                    if win.min {
                        cv.text(&foot_t.clone().center(), "згорнуто", 0.0, y + 35.0, w);
                    }
                }
            }
            if cv.hov(id) {
                cv.rect_line(0.0, head, w, body, 4.0, hex("#7FB4E8"), 1.0);
            }
            draw_icon(cv, icon(win.h), &win.title, 0.0, fy, 12.0);
            cv.text(&foot_t, &win.title, 16.0, fy, w - 32.0); // праворуч місце для «×»
            cv.hit(0.0, head, w, body + foot, id);
        } else {
            let cw = w / COLS as f32;
            let ch = body / ROWS as f32;
            const IC: f32 = 24.0;
            let mut caption: Option<&str> = None;
            for (k, win) in self.wins.iter().enumerate().skip(self.page * COLS * ROWS).take(COLS * ROWS) {
                let c = k - self.page * COLS * ROWS;
                let (x, y) = ((c % COLS) as f32 * cw, head + (c / COLS) as f32 * ch);
                let id = ID_WIN + k as i32;
                let (hov, act) = (cv.hov(id), win.h == self.active);
                let by = y + (ch - CELL) / 2.0;
                if hov || act {
                    cv.rect(x + 1.0, by + 0.5, cw - 2.0, CELL - 1.0, 5.0, hex(if hov { "#38FFFFFF" } else { "#20FFFFFF" }));
                }
                draw_icon(cv, icon(win.h), &win.title, x + (cw - IC) / 2.0, by + 4.0, IC);
                // рисочка, як на панелі завдань: довга - активне, коротка - відкрите, немає - згорнуте
                if act {
                    cv.rect(x + cw / 2.0 - 8.0, by + 31.0, 16.0, 2.0, 1.0, hex("#47A8FF"));
                } else if !win.min {
                    cv.rect(x + cw / 2.0 - 3.0, by + 31.0, 6.0, 2.0, 1.0, hex("#9FB6CC"));
                }
                if hov || (act && caption.is_none()) {
                    caption = Some(&win.title);
                }
                cv.hit(x, y, cw, ch, id);
            }
            if let Some(t) = caption {
                cv.text(&foot_t.clone().center(), t, 16.0, fy, w - 32.0);
            }
        }
        total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(h: isize) -> Win {
        Win { h, title: format!("w{h}"), min: false }
    }

    #[test]
    fn order_is_stable() {
        let hs = |v: Vec<Win>| v.iter().map(|x| x.h).collect::<Vec<_>>();
        assert_eq!(hs(merge(&[w(1), w(2), w(3)], vec![w(3), w(4), w(1)])), [1, 3, 4]);
        assert_eq!(hs(merge(&[], vec![w(2), w(1)])), [2, 1]);
    }

    #[test]
    fn paging_wraps() {
        assert_eq!((step(0, -1, 3), step(2, 1, 3), step(0, 1, 0)), (2, 0, 0));
    }

    #[test]
    fn titles() {
        assert_eq!(clean("\u{200E}✳ Звіт\u{200B} 😀"), "Звіт");
    }

    #[test]
    fn alpha_from_two_backgrounds() {
        // непрозорий червоний, прозорий, напівпрозорий білий
        let b = [0, 0, 255, 0, 0, 0, 0, 0, 128, 128, 128, 0, 0, 0, 0, 0];
        let w = [0, 0, 255, 0, 255, 255, 255, 0, 255, 255, 255, 0, 255, 255, 255, 0];
        let p = from_black_white(&b, &w, 2).unwrap();
        assert_eq!(p.data()[..12], [255, 0, 0, 255, 0, 0, 0, 0, 128, 128, 128, 128]);
    }

    #[test]
    fn shrink_averages() {
        let src: Vec<u8> = [0u8, 100].iter().flat_map(|v| [*v, *v, *v, 0]).collect();
        assert_eq!(shrink(&src, 2, (0, 0, 2, 1), 1, 1).unwrap().data(), [50, 50, 50, 255]);
    }
}
