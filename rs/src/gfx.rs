// Малювання: прості фігури, текст (fontdue) з тими ж розмірами, що в WPF-версії, переноси слів, підрізання, зони кліків.
use ab_glyph::{point, Font as AbFont, FontVec, PxScale};
use std::cell::Cell;
use std::collections::HashMap;
use tiny_skia as sk;

pub type Col = [u8; 4]; // r, g, b, a

/// "#RRGGBB" або "#AARRGGBB"
pub fn hex(s: &str) -> Col {
    let h = s.trim_start_matches('#');
    let v = u32::from_str_radix(h, 16).unwrap_or(0xFFFFFF);
    if h.len() > 6 {
        [(v >> 16) as u8, (v >> 8) as u8, v as u8, (v >> 24) as u8]
    } else {
        [(v >> 16) as u8, (v >> 8) as u8, v as u8, 255]
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Ff {
    Light,
    Reg,
    Semi,
    Bold,
    Sym,
    Mdl,
}

pub struct Fonts {
    f: Vec<FontVec>,
    adv: Vec<Vec<Cell<f32>>>,   // ширини символів до U+0600 у частках em; NaN - ще не рахували
    vert: Vec<(f32, f32, f32)>, // ascent, descent, line_gap у частках em
}

fn load(names: &[&str]) -> FontVec {
    for n in names {
        if let Ok(b) = std::fs::read(format!(r"C:\Windows\Fonts\{n}")) {
            if let Ok(f) = FontVec::try_from_vec(b) {
                return f;
            }
        }
    }
    let b = std::fs::read(r"C:\Windows\Fonts\arial.ttf").expect("no fonts");
    FontVec::try_from_vec(b).unwrap()
}

impl Fonts {
    pub fn new() -> Fonts {
        let f = vec![
            load(&["segoeuil.ttf"]),
            load(&["segoeui.ttf"]),
            load(&["seguisb.ttf"]),
            load(&["segoeuib.ttf"]),
            load(&["seguisym.ttf"]),
            load(&["segmdl2.ttf"]),
        ];
        let adv = f.iter().map(|_| vec![Cell::new(f32::NAN); 0x600]).collect();
        let vert = f
            .iter()
            .map(|x| {
                let em = x.units_per_em().unwrap_or(2048.0);
                (x.ascent_unscaled() / em, x.descent_unscaled() / em, x.line_gap_unscaled() / em)
            })
            .collect();
        Fonts { f, adv, vert }
    }
    /// Ширина символу в частках em; пошук у таблицях шрифту дорогий, тож результат пам'ятаємо
    fn adv(&self, ff: Ff, ch: char) -> f32 {
        let raw = || {
            let f = self.get(ff);
            f.h_advance_unscaled(f.glyph_id(ch)) / f.units_per_em().unwrap_or(2048.0)
        };
        let Some(c) = self.adv[ff as usize].get(ch as usize) else { return raw() };
        if c.get().is_nan() {
            c.set(raw());
        }
        c.get()
    }
    fn get(&self, ff: Ff) -> &FontVec {
        &self.f[ff as usize]
    }
    /// PxScale в ab_glyph - висота ascent+descent, а не em; переводимо з розміру шрифту в em
    fn scale(&self, ff: Ff, size: f32) -> PxScale {
        let f = self.get(ff);
        let em = f.units_per_em().unwrap_or(2048.0);
        PxScale::from(size * f.height_unscaled() / em)
    }
}

#[derive(Clone)]
pub struct T {
    pub size: f32,
    pub ff: Ff,
    pub col: Col,
    pub align: u8, // 0 ліворуч, 1 центр, 2 праворуч
    pub wrap: bool,
    pub trim: bool,
}

impl T {
    pub fn new(size: f32) -> T {
        T { size, ff: Ff::Reg, col: hex("#F2F5F8"), align: 0, wrap: false, trim: false }
    }
    pub fn ff(mut self, ff: Ff) -> T {
        self.ff = ff;
        self
    }
    pub fn semi(self) -> T {
        self.ff(Ff::Semi)
    }
    pub fn bold(self) -> T {
        self.ff(Ff::Bold)
    }
    pub fn light(self) -> T {
        self.ff(Ff::Light)
    }
    pub fn sym(self) -> T {
        self.ff(Ff::Sym)
    }
    pub fn mdl(self) -> T {
        self.ff(Ff::Mdl)
    }
    pub fn c(mut self, h: &str) -> T {
        let a = self.col[3];
        self.col = hex(h);
        if a < 255 && self.col[3] == 255 {
            self.col[3] = a;
        }
        self
    }
    pub fn rgb(mut self, c: Col) -> T {
        self.col = c;
        self
    }
    pub fn op(mut self, a: f32) -> T {
        self.col[3] = (self.col[3] as f32 * a).round() as u8;
        self
    }
    pub fn center(mut self) -> T {
        self.align = 1;
        self
    }
    pub fn right(mut self) -> T {
        self.align = 2;
        self
    }
    pub fn wrap(mut self) -> T {
        self.wrap = true;
        self
    }
    pub fn trim(mut self) -> T {
        self.trim = true;
        self
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub card: usize,
    pub id: i32,
}

type GlyphKey = (Ff, char, u32, u8);
type GlyphBmp = (i32, i32, usize, usize, Vec<u8>); // зсув від початку пера, розмір, покриття

pub struct Cv {
    pub pm: sk::Pixmap,
    pub s: f32,
    pub ox: f32,
    pub oy: f32,
    pub dry: bool,
    pub hits: Vec<Hit>,
    pub card: usize,
    pub hover: Option<(usize, i32)>,
    pub fill_h: f32,
    pub recolor: bool, // перефарбовувати те, що малюється: у палітру pal, а без неї - у світлу тему
    pub pal: Option<Pal>,
    pub fonts: Fonts,
    cache: HashMap<GlyphKey, GlyphBmp>,
    luts: HashMap<Col, Box<[f32; 256]>>, // покриття гліфа -> непрозорість, для кожного кольору тексту
    mask: Option<sk::Mask>,
    clip_px: Option<(i32, i32, i32, i32)>,
}

/// Меню «Тема»: значення ключа theme і підпис пункту
pub const THEMES: [(&str, &str); 10] = [
    ("auto", "Авто (як у Windows)"),
    ("dark", "Темна"),
    ("light", "Світла"),
    ("ocean", "Океан"),
    ("psm", "PSM"),
    ("nord", "Nord"),
    ("amber", "Графіт і бурштин"),
    ("forest", "Ліс"),
    ("paper", "Папір (світла)"),
    ("custom", "Своя (themeColors)"),
];

/// Меню «Тема › Прозорість фону»: значення glassAlpha і підпис (200 - типове)
pub const GLASS: [(i64, &str); 5] = [(255, "Непрозорий"), (230, "Щільний"), (200, "Типовий"), (160, "Прозорий"), (110, "Дуже прозорий")];

/// Власна палітра: тло, текст, акцент. Усі кольори віджета задані для темної теми і переводяться в палітру під час малювання
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Pal {
    pub bg: Col,
    pub text: Col,
    pub accent: Col,
}

fn lum(c: Col) -> f32 {
    (0.30 * c[0] as f32 + 0.59 * c[1] as f32 + 0.11 * c[2] as f32) / 255.0
}

/// a + (b - a) * t, непрозорість від a
fn mix(a: Col, b: Col, t: f32) -> Col {
    let f = |i: usize| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t).round().clamp(0.0, 255.0) as u8;
    [f(0), f(1), f(2), a[3]]
}

impl Pal {
    pub fn preset(name: &str) -> Option<Pal> {
        let (bg, text, accent) = match name {
            "ocean" => ("#102A43", "#E6F1FB", "#4FC3F7"),
            "psm" => ("#0E1621", "#DCE3EA", "#0078D4"),
            "nord" => ("#2E3440", "#ECEFF4", "#88C0D0"),
            "amber" => ("#1B1B1D", "#F1EFEA", "#FFB000"),
            "forest" => ("#14231C", "#E8F1EA", "#6FD39A"),
            "paper" => ("#F5EEDF", "#3B3126", "#9A4A1F"),
            _ => return None,
        };
        Some(Pal { bg: hex(bg), text: hex(text), accent: hex(accent) })
    }

    pub fn is_light(&self) -> bool {
        lum(self.bg) > 0.5
    }

    /// Колір напису поверх суцільного акценту
    pub fn on_accent(&self) -> Col {
        if lum(self.accent) > 0.5 { hex("#14181D") } else { hex("#FFFFFF") }
    }

    /// Колір темної теми -> колір палітри (непрозорість зберігається)
    pub fn map(&self, c: Col) -> Col {
        let (mx, mn) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
        if mx < 8 {
            return c; // тіні лишаються чорними
        }
        let (l, chroma) = (lum(c), mx - mn);
        let alpha = |mut o: Col| {
            o[3] = c[3];
            o
        };
        let bluish = c[2] == mx && c[1] > c[0];
        if bluish && chroma >= 48 {
            // синій акцент віджета: світліші відтінки тягнемо до кольору тексту, темніші - до тла
            let o = if l > 0.64 {
                mix(self.accent, self.text, ((l - 0.64) * 3.0).min(0.7))
            } else if l < 0.38 {
                mix(self.accent, self.bg, ((0.38 - l) * 3.0).min(0.8))
            } else {
                self.accent
            };
            return alpha(o);
        }
        if chroma < 48 {
            // нейтральні: за яскравістю на відрізку від тла картки (#121C27) до основного тексту (#F2F5F8)
            let t = ((l - 0.105) / 0.85).clamp(-0.2, 1.0);
            return alpha(mix(self.bg, self.text, t));
        }
        // кольори стану (зелений, жовтий, червоний) лишаються; на світлому тлі темнішають, темні заливки стають пастельними
        if !self.is_light() {
            c
        } else if l < 0.3 {
            alpha(mix(self.bg, c, 0.22))
        } else {
            theme_col(c)
        }
    }
}

/// Колір для світлої теми: світлі нейтральні (текст, прозорі білі підкладки) -> темні; світлі насичені -> трохи темніші
pub fn theme_col(c: Col) -> Col {
    let (r, g, b) = (c[0] as f32, c[1] as f32, c[2] as f32);
    let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
    let lum = (0.30 * r + 0.59 * g + 0.11 * b) / 255.0;
    if mx - mn < 30.0 && lum > 0.5 {
        [255 - c[0], 255 - c[1], 255 - c[2], c[3]]
    } else if lum > 0.42 {
        [(r * 0.72) as u8, (g * 0.72) as u8, (b * 0.72) as u8, c[3]]
    } else {
        c
    }
}

fn paint(c: Col) -> sk::Paint<'static> {
    let mut p = sk::Paint::default();
    p.set_color_rgba8(c[0], c[1], c[2], c[3]);
    p.anti_alias = true;
    p
}

pub fn rrect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<sk::Path> {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let k = 0.5523 * r;
    let mut p = sk::PathBuilder::new();
    p.move_to(x + r, y);
    p.line_to(x + w - r, y);
    p.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    p.line_to(x + w, y + h - r);
    p.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    p.line_to(x + r, y + h);
    p.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    p.line_to(x, y + r);
    p.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    p.close();
    p.finish()
}

/// Прямокутник із різними радіусами кутів (верх-ліво, верх-право, низ-право, низ-ліво)
pub fn rrect4(x: f32, y: f32, w: f32, h: f32, r: [f32; 4]) -> Option<sk::Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let k = 0.5523;
    let mut p = sk::PathBuilder::new();
    p.move_to(x + r[0], y);
    p.line_to(x + w - r[1], y);
    p.cubic_to(x + w - r[1] + k * r[1], y, x + w, y + r[1] - k * r[1], x + w, y + r[1]);
    p.line_to(x + w, y + h - r[2]);
    p.cubic_to(x + w, y + h - r[2] + k * r[2], x + w - r[2] + k * r[2], y + h, x + w - r[2], y + h);
    p.line_to(x + r[3], y + h);
    p.cubic_to(x + r[3] - k * r[3], y + h, x, y + h - r[3] + k * r[3], x, y + h - r[3]);
    p.line_to(x, y + r[0]);
    p.cubic_to(x, y + r[0] - k * r[0], x + r[0] - k * r[0], y, x + r[0], y);
    p.close();
    p.finish()
}

#[allow(dead_code)]
impl Cv {
    pub fn new(w: u32, h: u32, s: f32) -> Cv {
        Cv {
            pm: sk::Pixmap::new(w.max(1), h.max(1)).unwrap(),
            s,
            ox: 0.0,
            oy: 0.0,
            dry: false,
            hits: Vec::new(),
            card: 0,
            hover: None,
            fill_h: 0.0,
            recolor: false,
            pal: None,
            fonts: Fonts::new(),
            cache: HashMap::new(),
            luts: HashMap::new(),
            mask: None,
            clip_px: None,
        }
    }
    pub fn resize(&mut self, w: u32, h: u32) {
        self.pm = sk::Pixmap::new(w.max(1), h.max(1)).unwrap();
        self.mask = None;
        self.clip_px = None;
    }
    fn shade(&self, c: Col) -> Col {
        match (self.recolor, self.pal) {
            (false, _) => c,
            (true, Some(p)) => p.map(c),
            (true, None) => theme_col(c),
        }
    }
    /// Тло, рамки й накладки: у власній палітрі перефарбовуються, у стандартних темах кольори вже вибрані
    pub fn chrome_colors(&mut self) {
        self.recolor = self.pal.is_some();
    }
    fn tf(&self) -> sk::Transform {
        sk::Transform::from_row(self.s, 0.0, 0.0, self.s, self.ox * self.s, self.oy * self.s)
    }
    pub fn clear(&mut self) {
        self.pm.fill(sk::Color::TRANSPARENT);
        self.hits.clear();
    }
    pub fn set_clip(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32) {
        if self.dry {
            return;
        }
        let mut m = sk::Mask::new(self.pm.width(), self.pm.height()).unwrap();
        if let Some(p) = rrect(x, y, w, h, r) {
            m.fill_path(&p, sk::FillRule::Winding, true, self.tf());
        }
        self.mask = Some(m);
        self.clip_px = None;
    }
    /// Обрізання по точному прямокутнику в пікселях (не залежить від ox/oy і діє також на текст)
    pub fn set_clip_px(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        if self.dry {
            return;
        }
        let (w, h) = (self.pm.width() as i32, self.pm.height() as i32);
        let (x0, y0) = (x0.clamp(0, w), y0.clamp(0, h));
        let (x1, y1) = (x1.clamp(x0, w), y1.clamp(y0, h));
        let mut m = sk::Mask::new(self.pm.width(), self.pm.height()).unwrap();
        let stride = w as usize;
        let md = m.data_mut();
        for row in y0..y1 {
            let o = row as usize * stride;
            md[o + x0 as usize..o + x1 as usize].fill(255);
        }
        self.mask = Some(m);
        self.clip_px = Some((x0, y0, x1, y1));
    }
    pub fn clear_clip(&mut self) {
        self.mask = None;
        self.clip_px = None;
    }
    pub fn fill_path(&mut self, p: &sk::Path, c: Col) {
        let c = self.shade(c);
        if self.dry || c[3] == 0 {
            return;
        }
        let t = self.tf();
        self.pm.fill_path(p, &paint(c), sk::FillRule::Winding, t, self.mask.as_ref());
    }
    pub fn stroke_path(&mut self, p: &sk::Path, c: Col, w: f32, round: bool) {
        let c = self.shade(c);
        if self.dry || c[3] == 0 {
            return;
        }
        let mut st = sk::Stroke::default();
        st.width = w;
        if round {
            st.line_cap = sk::LineCap::Round;
            st.line_join = sk::LineJoin::Round;
        }
        let t = self.tf();
        self.pm.stroke_path(p, &paint(c), &st, t, self.mask.as_ref());
    }
    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: Col) {
        if let Some(p) = rrect(x, y, w, h, r) {
            self.fill_path(&p, c);
        }
    }
    pub fn rect4(&mut self, x: f32, y: f32, w: f32, h: f32, r: [f32; 4], c: Col) {
        if let Some(p) = rrect4(x, y, w, h, r) {
            self.fill_path(&p, c);
        }
    }
    pub fn rect_line(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: Col, lw: f32) {
        if let Some(p) = rrect(x + lw / 2.0, y + lw / 2.0, w - lw, h - lw, (r - lw / 2.0).max(0.0)) {
            self.stroke_path(&p, c, lw, false);
        }
    }
    pub fn vgrad(&mut self, x: f32, y: f32, w: f32, h: f32, r: [f32; 4], c0: Col, c1: Col) {
        if self.dry {
            return;
        }
        let (c0, c1) = (self.shade(c0), self.shade(c1));
        let sh = sk::LinearGradient::new(
            sk::Point::from_xy(0.0, y),
            sk::Point::from_xy(0.0, y + h),
            vec![
                sk::GradientStop::new(0.0, sk::Color::from_rgba8(c0[0], c0[1], c0[2], c0[3])),
                sk::GradientStop::new(1.0, sk::Color::from_rgba8(c1[0], c1[1], c1[2], c1[3])),
            ],
            sk::SpreadMode::Pad,
            sk::Transform::identity(),
        );
        if let (Some(sh), Some(p)) = (sh, rrect4(x, y, w, h, r)) {
            let mut pt = sk::Paint::default();
            pt.shader = sh;
            pt.anti_alias = true;
            let t = self.tf();
            self.pm.fill_path(&p, &pt, sk::FillRule::Winding, t, self.mask.as_ref());
        }
    }
    pub fn circle(&mut self, cx: f32, cy: f32, r: f32, c: Col) {
        if let Some(p) = sk::PathBuilder::from_circle(cx, cy, r) {
            self.fill_path(&p, c);
        }
    }
    pub fn circle_line(&mut self, cx: f32, cy: f32, r: f32, c: Col, w: f32) {
        if let Some(p) = sk::PathBuilder::from_circle(cx, cy, r) {
            self.stroke_path(&p, c, w, false);
        }
    }
    pub fn ellipse(&mut self, x: f32, y: f32, w: f32, h: f32, c: Col) {
        if let Some(r) = sk::Rect::from_xywh(x, y, w, h) {
            if let Some(p) = sk::PathBuilder::from_oval(r) {
                self.fill_path(&p, c);
            }
        }
    }
    pub fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, c: Col, w: f32, round: bool) {
        let mut pb = sk::PathBuilder::new();
        pb.move_to(x1, y1);
        pb.line_to(x2, y2);
        if let Some(p) = pb.finish() {
            self.stroke_path(&p, c, w, round);
        }
    }
    pub fn polyline(&mut self, pts: &[(f32, f32)], c: Col, w: f32) {
        if pts.len() < 2 {
            return;
        }
        let mut pb = sk::PathBuilder::new();
        pb.move_to(pts[0].0, pts[0].1);
        for p in &pts[1..] {
            pb.line_to(p.0, p.1);
        }
        if let Some(p) = pb.finish() {
            self.stroke_path(&p, c, w, true);
        }
    }
    /// Дуга за годинниковою стрілкою; кути в градусах, 0 = праворуч (як у WPF)
    pub fn arc(&mut self, cx: f32, cy: f32, r: f32, a0: f32, sweep: f32, c: Col, w: f32) {
        let n = ((sweep.abs() / 3.0).ceil() as i32).max(2);
        let mut pts = Vec::new();
        for i in 0..=n {
            let a = (a0 + sweep * i as f32 / n as f32).to_radians();
            pts.push((cx + r * a.cos(), cy + r * a.sin()));
        }
        self.polyline(&pts, c, w);
    }
    pub fn poly_fill(&mut self, pts: &[(f32, f32)], c: Col) {
        if pts.len() < 3 {
            return;
        }
        let mut pb = sk::PathBuilder::new();
        pb.move_to(pts[0].0, pts[0].1);
        for p in &pts[1..] {
            pb.line_to(p.0, p.1);
        }
        pb.close();
        if let Some(p) = pb.finish() {
            self.fill_path(&p, c);
        }
    }
    pub fn poly_line_closed(&mut self, pts: &[(f32, f32)], c: Col, w: f32) {
        if pts.len() < 3 {
            return;
        }
        let mut pb = sk::PathBuilder::new();
        pb.move_to(pts[0].0, pts[0].1);
        for p in &pts[1..] {
            pb.line_to(p.0, p.1);
        }
        pb.close();
        if let Some(p) = pb.finish() {
            self.stroke_path(&p, c, w, true);
        }
    }
    pub fn hov(&self, id: i32) -> bool {
        self.hover == Some((self.card, id))
    }
    pub fn hit(&mut self, x: f32, y: f32, w: f32, h: f32, id: i32) {
        let s = self.s;
        self.hits.push(Hit { x0: (self.ox + x) * s, y0: (self.oy + y) * s, x1: (self.ox + x + w) * s, y1: (self.oy + y + h) * s, card: self.card, id });
    }

    // ---------------------------------------------------------------- текст

    /// Гліф із субпіксельним зсувом по X (чверті пікселя), baseline на цілому пікселі
    fn rasterize(fonts: &Fonts, ff: Ff, ch: char, px: f32, q: u8) -> GlyphBmp {
        let font = fonts.get(ff);
        let g = font.glyph_id(ch).with_scale_and_position(fonts.scale(ff, px), point(q as f32 / 4.0, 0.0));
        let Some(og) = font.outline_glyph(g) else { return (0, 0, 0, 0, Vec::new()) };
        let b = og.px_bounds();
        let (w, h) = ((b.max.x - b.min.x).ceil() as usize, (b.max.y - b.min.y).ceil() as usize);
        let mut data = vec![0u8; w * h];
        og.draw(|x, y, c| {
            let (x, y) = (x as usize, y as usize);
            if x < w && y < h {
                data[y * w + x] = (c.clamp(0.0, 1.0) * 255.0) as u8;
            }
        });
        (b.min.x.floor() as i32, b.min.y.floor() as i32, w, h, data)
    }

    fn adv(&self, ff: Ff, ch: char, size: f32) -> f32 {
        self.fonts.adv(ff, ch) * size
    }

    pub fn width(&self, t: &T, s: &str) -> f32 {
        s.chars().map(|c| self.adv(t.ff, c, t.size)).sum()
    }

    pub fn line_h(&self, t: &T) -> f32 {
        let (asc, desc, gap) = self.fonts.vert[t.ff as usize];
        (asc - desc + gap) * t.size
    }
    fn ascent(&self, t: &T) -> f32 {
        self.fonts.vert[t.ff as usize].0 * t.size
    }

    /// Верх і низ самих цифр (без полів рядка) для тексту, намальованого в y; у цілих пікселях екрана, як у draw_line
    pub fn digits_y(&self, t: &T, y: f32) -> (f32, f32) {
        let base = ((self.oy + y + self.ascent(t)) * self.s).round();
        let h = (0.7 * t.size * self.s).round(); // висота цифр Segoe UI
        ((base - h) / self.s - self.oy, base / self.s - self.oy)
    }

    fn wrap_lines(&self, t: &T, s: &str, w: f32) -> Vec<String> {
        let mut out = Vec::new();
        for para in s.split('\n') {
            if !t.wrap || w <= 0.0 {
                out.push(para.to_string());
                continue;
            }
            let mut cur = String::new();
            let mut cw = 0.0;
            for word in para.split(' ') {
                let ww = self.width(t, word);
                let sp = if cur.is_empty() { 0.0 } else { self.adv(t.ff, ' ', t.size) };
                if !cur.is_empty() && cw + sp + ww > w {
                    out.push(std::mem::take(&mut cur));
                    cw = 0.0;
                }
                if cur.is_empty() {
                    // дуже довге слово розбиваємо за символами
                    if ww > w {
                        let mut piece = String::new();
                        let mut pw = 0.0;
                        for ch in word.chars() {
                            let a = self.adv(t.ff, ch, t.size);
                            if pw + a > w && !piece.is_empty() {
                                out.push(std::mem::take(&mut piece));
                                pw = 0.0;
                            }
                            piece.push(ch);
                            pw += a;
                        }
                        cur = piece;
                        cw = pw;
                    } else {
                        cur = word.to_string();
                        cw = ww;
                    }
                } else {
                    cur.push(' ');
                    cur.push_str(word);
                    cw += sp + ww;
                }
            }
            out.push(cur);
        }
        out
    }

    fn ellipsize(&self, t: &T, s: &str, w: f32) -> String {
        if w <= 0.0 || self.width(t, s) <= w {
            return s.to_string();
        }
        let ell = '…';
        let ew = self.adv(t.ff, ell, t.size);
        let mut out = String::new();
        let mut cw = 0.0;
        for ch in s.chars() {
            let a = self.adv(t.ff, ch, t.size);
            if cw + a + ew > w {
                break;
            }
            out.push(ch);
            cw += a;
        }
        out.push(ell);
        out
    }

    /// Розміри тексту без малювання: (ширина найдовшого рядка, висота)
    pub fn measure(&self, t: &T, s: &str, w: f32) -> (f32, f32) {
        let lines = self.wrap_lines(t, s, w);
        let mw = lines.iter().map(|l| self.width(t, l)).fold(0.0, f32::max);
        (mw, lines.len() as f32 * self.line_h(t))
    }

    /// Малює блок тексту в прямокутнику з лівим верхнім кутом (x, y) і шириною w; повертає висоту блоку
    pub fn text(&mut self, t: &T, s: &str, x: f32, y: f32, w: f32) -> f32 {
        let lines = self.wrap_lines(t, s, w);
        let lh = self.line_h(t);
        let n = lines.len();
        if self.dry {
            return lh * n as f32;
        }
        let asc = self.ascent(t);
        for (i, l) in lines.iter().enumerate() {
            let l = if t.trim && !t.wrap { self.ellipsize(t, l, w) } else { l.clone() };
            let lw = self.width(t, &l);
            let lx = match t.align {
                1 => x + (w - lw) / 2.0,
                2 => x + w - lw,
                _ => x,
            };
            self.draw_line(t, &l, lx, y + i as f32 * lh + asc);
        }
        lh * n as f32
    }

    fn draw_line(&mut self, t: &T, text: &str, x: f32, base: f32) {
        let s = self.s;
        let ps = t.size * s;
        let mut pen = (self.ox + x) * s;
        let by = ((self.oy + base) * s).round() as i32;
        let (w, h) = (self.pm.width() as i32, self.pm.height() as i32);
        let (cx0, cy0, cx1, cy1) = self.clip_px.unwrap_or((0, 0, w, h));
        let col = self.shade(t.col);
        let Cv { pm, fonts, cache, luts, .. } = self;
        if luts.len() > 128 {
            luts.clear(); // кольори з плавною появою не мають накопичуватись
        }
        let lut = luts.entry(col).or_insert_with(|| {
            // світлий текст на темному виглядає тонше за лінійного змішування: трохи підсилюємо покриття (як гамма в DirectWrite)
            let lum = (0.30 * col[0] as f32 + 0.59 * col[1] as f32 + 0.11 * col[2] as f32) / 255.0;
            let expo = 1.0 - 0.32 * lum;
            Box::new(std::array::from_fn(|i| (i as f32 / 255.0).powf(expo) * (col[3] as f32 / 255.0)))
        });
        let data = pm.data_mut();
        for ch in text.chars() {
            let adv = fonts.adv(t.ff, ch) * t.size * s;
            if ch != ' ' {
                let ix = pen.floor();
                let q = (((pen - ix) * 4.0) as u8).min(3);
                let key = (t.ff, ch, (ps * 16.0).round() as u32, q);
                let (ox, oy, gw, gh, bm) = &*cache.entry(key).or_insert_with(|| Cv::rasterize(fonts, t.ff, ch, ps, q));
                let (gx, gy) = (ix as i32 + ox, by + oy);
                // видима частина гліфа
                let (c0, c1) = ((cx0 - gx).max(0), (cx1 - gx).min(*gw as i32));
                let (r0, r1) = ((cy0 - gy).max(0), (cy1 - gy).min(*gh as i32));
                if c0 < c1 {
                    for row in r0..r1 {
                        let src = &bm[row as usize * gw..][c0 as usize..c1 as usize];
                        let o = (((gy + row) * w + gx + c0) * 4) as usize;
                        for (px, &m) in data[o..].chunks_exact_mut(4).zip(src) {
                            let cov = lut[m as usize];
                            if cov <= 0.0 {
                                continue;
                            }
                            let inv = 1.0 - cov;
                            px[0] = (col[0] as f32 * cov + px[0] as f32 * inv) as u8;
                            px[1] = (col[1] as f32 * cov + px[1] as f32 * inv) as u8;
                            px[2] = (col[2] as f32 * cov + px[2] as f32 * inv) as u8;
                            px[3] = (255.0 * cov + px[3] as f32 * inv) as u8;
                        }
                    }
                }
            }
            pen += adv;
        }
    }
}

impl Cv {
    /// Малює піксельну картинку в прямокутник (x, y, w, h); round - радіус заокруглення клипу
    pub fn image(&mut self, img: &sk::Pixmap, x: f32, y: f32, w: f32, h: f32, round: f32) {
        if self.dry {
            return;
        }
        let (iw, ih) = (img.width() as f32, img.height() as f32);
        let t = self.tf().pre_translate(x, y).pre_scale(w / iw, h / ih);
        let mut pp = sk::PixmapPaint::default();
        pp.quality = sk::FilterQuality::Bilinear;
        if round > 0.0 {
            let mut m = sk::Mask::new(self.pm.width(), self.pm.height()).unwrap();
            if let Some(p) = rrect(x, y, w, h, round) {
                m.fill_path(&p, sk::FillRule::Winding, true, self.tf());
            }
            if let Some(existing) = &self.mask {
                for (a, b) in m.data_mut().iter_mut().zip(existing.data().iter()) {
                    *a = ((*a as u16 * *b as u16) / 255) as u8;
                }
            }
            self.pm.draw_pixmap(0, 0, img.as_ref(), &pp, t, Some(&m));
        } else {
            self.pm.draw_pixmap(0, 0, img.as_ref(), &pp, t, self.mask.as_ref());
        }
    }
}

/// RGB/GRAY-дані JPEG -> Pixmap
pub fn jpeg_to_pixmap(bytes: &[u8]) -> Option<sk::Pixmap> {
    let mut dec = jpeg_decoder::Decoder::new(bytes);
    let px = dec.decode().ok()?;
    let info = dec.info()?;
    let (w, h) = (info.width as u32, info.height as u32);
    let mut pm = sk::Pixmap::new(w, h)?;
    let d = pm.data_mut();
    for i in 0..(w * h) as usize {
        let (r, g, b) = match info.pixel_format {
            jpeg_decoder::PixelFormat::RGB24 => (px[i * 3], px[i * 3 + 1], px[i * 3 + 2]),
            jpeg_decoder::PixelFormat::L8 => (px[i], px[i], px[i]),
            _ => return None,
        };
        d[i * 4] = r;
        d[i * 4 + 1] = g;
        d[i * 4 + 2] = b;
        d[i * 4 + 3] = 255;
    }
    Some(pm)
}
