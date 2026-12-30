//! Vector & typography painter matching Smooth's exact `Painter` / `Shared` / `Bitmap` interface.
use crate::gfx::{bgra_to_rgba, Result};
use crate::icons::{draw_icon, draw_weather_emoji, rounded_rect_path};
use ab_glyph::{point, Font, FontArc, GlyphId, PxScale, ScaleFont};
use smooth_shapes::color::Color;
use smooth_shapes::{rect, Rect};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::rc::Rc;
use tiny_skia::{
    FillRule, GradientStop, LineCap, LineJoin, LinearGradient, Mask, Paint, PathBuilder, Pixmap,
    SpreadMode, Stroke, Transform,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    pub weight: u16,
    pub align: Align,
    pub color: Color,
    pub wrap: bool,
}

struct FontBank {
    regular: Vec<FontArc>,
    medium: Vec<FontArc>,
    semibold: Vec<FontArc>,
    bold: Vec<FontArc>,
}

impl FontBank {
    fn pick(&self, weight: u16) -> &[FontArc] {
        if weight >= 700 {
            &self.bold
        } else if weight >= 600 {
            &self.semibold
        } else if weight >= 500 {
            &self.medium
        } else {
            &self.regular
        }
    }

    fn glyph_for(&self, weight: u16, ch: char) -> (&FontArc, GlyphId) {
        let list = self.pick(weight);
        for f in list {
            let id = f.glyph_id(ch);
            if id.0 != 0 {
                return (f, id);
            }
        }
        let f = &list[0];
        (f, f.glyph_id(ch))
    }
}

fn px_scale(font: &FontArc, px_per_em: f32) -> PxScale {
    let upm = font.units_per_em().unwrap_or(1000.0).max(1.0);
    PxScale::from(px_per_em * font.height_unscaled() / upm)
}

fn load_font(path: &str) -> Option<FontArc> {
    let bytes = std::fs::read(path).ok()?;
    FontArc::try_from_vec(bytes).ok()
}

fn build_bank(custom_family: &str) -> Result<FontBank> {
    let regular_candidates = [
        "/usr/share/fonts/opentype/fira/FiraSans-Regular.otf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/open-sans/OpenSans-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ];
    let medium_candidates = [
        "/usr/share/fonts/opentype/fira/FiraSans-Medium.otf",
        "/usr/share/fonts/truetype/open-sans/OpenSans-Semibold.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ];
    let semibold_candidates = [
        "/usr/share/fonts/opentype/fira/FiraSans-SemiBold.otf",
        "/usr/share/fonts/truetype/open-sans/OpenSans-Semibold.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    ];
    let bold_candidates = [
        "/usr/share/fonts/opentype/fira/FiraSans-Bold.otf",
        "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
        "/usr/share/fonts/truetype/open-sans/OpenSans-Bold.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    ];

    let mut custom_reg = None;
    let mut custom_bold = None;
    if !custom_family.is_empty() {
        let needle = custom_family.to_lowercase().replace(' ', "");
        if let Some((r, b)) = find_custom_font_files(&needle) {
            custom_reg = load_font(&r);
            custom_bold = b.and_then(|p| load_font(&p)).or_else(|| custom_reg.clone());
        }
    }

    let collect = |first: Option<FontArc>, paths: &[&str]| -> Vec<FontArc> {
        let mut v = Vec::new();
        if let Some(f) = first {
            v.push(f);
        }
        for p in paths {
            if let Some(f) = load_font(p) {
                v.push(f);
            }
        }
        v
    };

    let regular = collect(custom_reg.clone(), &regular_candidates);
    if regular.is_empty() {
        return Err("no usable TrueType/OpenType system fonts found in /usr/share/fonts".into());
    }
    let medium = {
        let v = collect(custom_reg, &medium_candidates);
        if v.is_empty() { regular.clone() } else { v }
    };
    let semibold = {
        let v = collect(custom_bold.clone(), &semibold_candidates);
        if v.is_empty() { regular.clone() } else { v }
    };
    let bold = {
        let v = collect(custom_bold, &bold_candidates);
        if v.is_empty() { semibold.clone() } else { v }
    };
    Ok(FontBank { regular, medium, semibold, bold })
}

fn find_custom_font_files(needle: &str) -> Option<(String, Option<String>)> {
    let mut reg = None;
    let mut bold = None;
    fn walk(dir: &Path, needle: &str, reg: &mut Option<String>, bold: &mut Option<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, needle, reg, bold);
            } else if matches!(p.extension().and_then(|x| x.to_str()), Some("ttf" | "otf")) {
                let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_lowercase().replace(['-', '_', ' '], "");
                if stem.contains(needle) && !stem.contains("italic") {
                    let s = p.to_string_lossy().into_owned();
                    if stem.contains("bold") || stem.contains("semibold") {
                        if bold.is_none() {
                            *bold = Some(s);
                        }
                    } else if reg.is_none() {
                        *reg = Some(s);
                    }
                }
            }
        }
    }
    walk(Path::new("/usr/share/fonts"), needle, &mut reg, &mut bold);
    reg.map(|r| (r, bold))
}

type Widths = HashMap<(String, u32, u16), (f32, f32)>;

pub struct Shared {
    bank: RefCell<FontBank>,
    locale: RefCell<String>,
    widths: RefCell<Widths>,
    cut: RefCell<Option<BTreeSet<String>>>,
}

impl Shared {
    pub fn new() -> Result<Self> {
        Ok(Self {
            bank: RefCell::new(build_bank("")?),
            locale: RefCell::new("en".into()),
            widths: RefCell::new(HashMap::new()),
            cut: RefCell::new(None),
        })
    }

    pub fn set_family(&self, name: &str) {
        if let Ok(b) = build_bank(name) {
            *self.bank.borrow_mut() = b;
            self.widths.borrow_mut().clear();
        }
    }

    pub fn has_family(&self, name: &str) -> bool {
        if name.is_empty() {
            return true;
        }
        let needle = name.to_lowercase().replace(' ', "");
        find_custom_font_files(&needle).is_some()
    }

    pub fn set_locale(&self, tag: &str) {
        if *self.locale.borrow() != tag {
            *self.locale.borrow_mut() = tag.into();
            self.widths.borrow_mut().clear();
        }
    }

    pub fn cut(&self) -> Vec<String> {
        self.cut.replace(Some(BTreeSet::new())).into_iter().flatten().collect()
    }

    fn advance_char<'b>(&self, bank: &'b FontBank, ch: char, size: f32, weight: u16, prev: Option<(&FontArc, GlyphId)>) -> (f32, (&'b FontArc, GlyphId)) {
        if ch.is_ascii_digit() {
            // Tabular numerals: every digit 0-9 uses the exact advance of '0'.
            let (f0, g0) = bank.glyph_for(weight, '0');
            let sf = f0.as_scaled(px_scale(f0, size));
            let (_, gd) = bank.glyph_for(weight, ch);
            return (sf.h_advance(g0), (f0, gd));
        }
        let (f, g) = bank.glyph_for(weight, ch);
        let sf = f.as_scaled(px_scale(f, size));
        let mut adv = sf.h_advance(g);
        if let Some((pf, pg)) = prev {
            if std::ptr::eq(pf, f) {
                adv += sf.kern(pg, g);
            }
        }
        (adv, (f, g))
    }

    fn line_width(&self, bank: &FontBank, text: &str, size: f32, weight: u16) -> f32 {
        match text.trim() {
            "☀️" | "☀" | "🌙" | "⛅" | "☁️" | "☁" | "🌫️" | "🌫" | "🌧️" | "🌧" | "🌨️" | "🌨" | "⛈️" | "⛈" => {
                return size * 1.15;
            }
            _ => {}
        }
        let mut w = 0.0;
        let mut prev = None;
        for ch in text.chars() {
            if ch == '\n' {
                continue;
            }
            let (adv, cur) = self.advance_char(bank, ch, size, weight, prev);
            w += adv;
            prev = Some(cur);
        }
        w
    }

    fn line_height(bank: &FontBank, size: f32, weight: u16) -> f32 {
        let f = &bank.pick(weight)[0];
        let sf = f.as_scaled(px_scale(f, size));
        (sf.height() + sf.line_gap()).max(size * 1.28)
    }

    fn wrap_lines<'b>(&self, bank: &FontBank, text: &'b str, size: f32, weight: u16, max_w: f32) -> Vec<String> {
        let mut lines = Vec::new();
        for para in text.split('\n') {
            if para.is_empty() {
                lines.push(String::new());
                continue;
            }
            let mut cur = String::new();
            let mut cur_w = 0.0;
            let space_w = self.line_width(bank, " ", size, weight);
            for word in para.split_whitespace() {
                let ww = self.line_width(bank, word, size, weight);
                if cur.is_empty() {
                    cur.push_str(word);
                    cur_w = ww;
                } else if cur_w + space_w + ww <= max_w + 0.5 {
                    cur.push(' ');
                    cur.push_str(word);
                    cur_w += space_w + ww;
                } else {
                    lines.push(std::mem::take(&mut cur));
                    cur.push_str(word);
                    cur_w = ww;
                }
            }
            if !cur.is_empty() {
                lines.push(cur);
            }
        }
        if lines.is_empty() {
            lines.push(String::new());
        }
        lines
    }

    pub fn measure(&self, text: &str, size: f32, weight: u16, wrap: Option<f32>) -> (f32, f32) {
        if text.is_empty() {
            let bank = self.bank.borrow();
            return (0.0, Self::line_height(&bank, size, weight));
        }
        let key = (text.to_string(), (size * 100.0) as u32, weight);
        if wrap.is_none() {
            if let Some(&m) = self.widths.borrow().get(&key) {
                return m;
            }
        }
        let bank = self.bank.borrow();
        let lh = Self::line_height(&bank, size, weight);
        let out = match wrap {
            None => (self.line_width(&bank, text, size, weight), lh),
            Some(max_w) => {
                let lines = self.wrap_lines(&bank, text, size, weight, max_w.max(1.0));
                let widest = lines.iter().map(|l| self.line_width(&bank, l, size, weight)).fold(0.0, f32::max);
                (widest, lines.len() as f32 * lh)
            }
        };
        if wrap.is_none() {
            let mut cache = self.widths.borrow_mut();
            if cache.len() > 2500 {
                cache.clear();
            }
            cache.insert(key, out);
        }
        out
    }

    pub fn char_at(&self, text: &str, size: f32, weight: u16, x: f32) -> usize {
        if x <= 0.0 || text.is_empty() {
            return 0;
        }
        let bank = self.bank.borrow();
        let mut pos = 0.0;
        let mut prev = None;
        for (idx, ch) in text.chars().enumerate() {
            let (adv, cur) = self.advance_char(&bank, ch, size, weight, prev);
            if x < pos + adv * 0.5 {
                return idx;
            }
            pos += adv;
            prev = Some(cur);
        }
        text.chars().count()
    }
}

/// Premultiplied image in memory (stores both BGRA for compatibility and RGBA for `tiny-skia` blitting).
pub struct Bitmap {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
    pub rgba: Vec<u8>,
}

impl Bitmap {
    pub fn new(w: u32, h: u32, bgra: Vec<u8>) -> Rc<Bitmap> {
        assert_eq!(bgra.len(), (w * h * 4) as usize);
        let rgba = bgra_to_rgba(&bgra);
        Rc::new(Bitmap { w, h, bgra, rgba })
    }
}

pub struct Painter<'a> {
    pm: &'a RefCell<Pixmap>,
    shared: &'a Shared,
    origin: (f32, f32), // physical pixel offset
    pub scale: f32,
    pub size: (f32, f32),
    seen: Rect,
    clips: Vec<Rect>,
}

fn sk_color(c: Color) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba(
        c.r.clamp(0.0, 1.0),
        c.g.clamp(0.0, 1.0),
        c.b.clamp(0.0, 1.0),
        c.a.clamp(0.0, 1.0),
    )
    .unwrap_or(tiny_skia::Color::TRANSPARENT)
}

impl<'a> Painter<'a> {
    pub fn new(pm: &'a RefCell<Pixmap>, shared: &'a Shared, origin: (f32, f32), scale: f32, size: (f32, f32)) -> Self {
        Self {
            pm,
            shared,
            origin,
            scale,
            size,
            seen: rect(0.0, 0.0, size.0, size.1),
            clips: Vec::new(),
        }
    }

    pub fn shared(&self) -> &'a Shared {
        self.shared
    }

    pub fn area(&self) -> Rect {
        rect(0.0, 0.0, self.size.0, self.size.1)
    }

    pub fn sees(&self, a: Rect) -> bool {
        a.x < self.seen.right() && a.right() > self.seen.x && a.y < self.seen.bottom() && a.bottom() > self.seen.y
    }

    fn to_px(&self, a: Rect) -> Rect {
        rect(
            self.origin.0 + a.x * self.scale,
            self.origin.1 + a.y * self.scale,
            a.w * self.scale,
            a.h * self.scale,
        )
    }

    fn seen_px(&self) -> (i32, i32, i32, i32) {
        let p = self.to_px(self.seen);
        (
            p.x.floor() as i32,
            p.y.floor() as i32,
            p.right().ceil() as i32,
            p.bottom().ceil() as i32,
        )
    }

    fn build_clip_mask(&self, pw: u32, ph: u32) -> Option<Mask> {
        if self.clips.is_empty() {
            return None;
        }
        let mut mask = Mask::new(pw, ph)?;
        let p = self.to_px(self.seen);
        if let Some(r) = tiny_skia::Rect::from_xywh(p.x, p.y, p.w.max(0.1), p.h.max(0.1)) {
            let path = PathBuilder::from_rect(r);
            mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
        }
        Some(mask)
    }

    pub fn fill(&self, a: Rect, radius: f32, col: Color) {
        if col.a <= 0.0 || a.w <= 0.0 || a.h <= 0.0 || !self.sees(a) {
            return;
        }
        let pa = self.to_px(a);
        let Some(path) = rounded_rect_path(pa, radius * self.scale) else { return };
        let mut paint = Paint::default();
        paint.set_color(sk_color(col));
        paint.anti_alias = true;
        let mut pm = self.pm.borrow_mut();
        let mask = self.build_clip_mask(pm.width(), pm.height());
        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), mask.as_ref());
    }

    pub fn fill_gradient(&self, a: Rect, radius: f32, stops: &[(f32, Color)], horizontal: bool) {
        if stops.is_empty() || a.w <= 0.0 || a.h <= 0.0 || !self.sees(a) {
            return;
        }
        let pa = self.to_px(a);
        let Some(path) = rounded_rect_path(pa, radius * self.scale) else { return };
        let gstops: Vec<GradientStop> = stops.iter().map(|(pos, c)| GradientStop::new(pos.clamp(0.0, 1.0), sk_color(*c))).collect();
        let start = tiny_skia::Point::from_xy(pa.x, pa.y);
        let end = if horizontal {
            tiny_skia::Point::from_xy(pa.right(), pa.y)
        } else {
            tiny_skia::Point::from_xy(pa.x, pa.bottom())
        };
        let Some(shader) = LinearGradient::new(start, end, gstops, SpreadMode::Pad, Transform::identity()) else {
            self.fill(a, radius, stops[0].1);
            return;
        };
        let paint = Paint { shader, anti_alias: true, ..Paint::default() };
        let mut pm = self.pm.borrow_mut();
        let mask = self.build_clip_mask(pm.width(), pm.height());
        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), mask.as_ref());
    }

    pub fn stroke(&self, a: Rect, radius: f32, width: f32, col: Color) {
        if col.a <= 0.0 || width <= 0.0 || a.w <= 0.0 || a.h <= 0.0 || !self.sees(a) {
            return;
        }
        let inset = a.inset(width * 0.5, width * 0.5);
        let pa = self.to_px(inset);
        let r = (radius - width * 0.5).max(0.0) * self.scale;
        let Some(path) = rounded_rect_path(pa, r) else { return };
        let mut paint = Paint::default();
        paint.set_color(sk_color(col));
        paint.anti_alias = true;
        let stroke = Stroke { width: width * self.scale, ..Stroke::default() };
        let mut pm = self.pm.borrow_mut();
        let mask = self.build_clip_mask(pm.width(), pm.height());
        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), mask.as_ref());
    }

    pub fn circle(&self, x: f32, y: f32, radius: f32, col: Color) {
        if col.a <= 0.0 || radius <= 0.0 || !self.sees(rect(x - radius, y - radius, radius * 2.0, radius * 2.0)) {
            return;
        }
        let cx = self.origin.0 + x * self.scale;
        let cy = self.origin.1 + y * self.scale;
        let Some(path) = PathBuilder::from_circle(cx, cy, radius * self.scale) else { return };
        let mut paint = Paint::default();
        paint.set_color(sk_color(col));
        paint.anti_alias = true;
        let mut pm = self.pm.borrow_mut();
        let mask = self.build_clip_mask(pm.width(), pm.height());
        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), mask.as_ref());
    }

    #[allow(clippy::too_many_arguments)]
    pub fn arc(&self, x: f32, y: f32, radius: f32, width: f32, from: f32, to: f32, col: Color) {
        let len = (to - from).clamp(0.0, 1.0);
        if len <= 0.002 || col.a <= 0.0 || radius <= 0.0 {
            return;
        }
        let cx = self.origin.0 + x * self.scale;
        let cy = self.origin.1 + y * self.scale;
        let pr = radius * self.scale;
        let mut paint = Paint::default();
        paint.set_color(sk_color(col));
        paint.anti_alias = true;
        let stroke = Stroke {
            width: width * self.scale,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        let path = if len >= 0.999 {
            PathBuilder::from_circle(cx, cy, pr)
        } else {
            let steps = ((len * 64.0).ceil() as usize).max(6);
            let mut pb = PathBuilder::new();
            for i in 0..=steps {
                let t = from + len * (i as f32 / steps as f32);
                let (s, c) = (t * std::f32::consts::TAU).sin_cos();
                let (px, py) = (cx + pr * s, cy - pr * c);
                if i == 0 {
                    pb.move_to(px, py);
                } else {
                    pb.line_to(px, py);
                }
            }
            pb.finish()
        };
        let Some(path) = path else { return };
        let mut pm = self.pm.borrow_mut();
        let mask = self.build_clip_mask(pm.width(), pm.height());
        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), mask.as_ref());
    }

    #[allow(clippy::too_many_arguments)]
    pub fn ring(&self, x: f32, y: f32, radius: f32, width: f32, value: f32, col: Color, track: Color) {
        self.arc(x, y, radius, width, 0.0, 1.0, track);
        self.arc(x, y, radius, width, 0.0, value.clamp(0.0, 1.0), col);
    }

    pub fn chart(&self, a: Rect, values: &[f32], width: f32, col: Color, fill: bool) {
        if values.len() < 2 || a.w <= 0.0 || a.h <= 0.0 || !self.sees(a) {
            return;
        }
        let pa = self.to_px(a);
        let step = pa.w / (values.len() - 1) as f32;
        let pt = |i: usize| (pa.x + i as f32 * step, pa.bottom() - values[i].clamp(0.0, 1.0) * pa.h);
        let mut pm = self.pm.borrow_mut();
        let mask = self.build_clip_mask(pm.width(), pm.height());

        if fill {
            let mut pb = PathBuilder::new();
            pb.move_to(pa.x, pa.bottom());
            let p0 = pt(0);
            pb.line_to(p0.0, p0.1);
            for i in 1..values.len() {
                let (a0, a1) = (pt(i - 1), pt(i));
                let mx = (a0.0 + a1.0) * 0.5;
                pb.cubic_to(mx, a0.1, mx, a1.1, a1.0, a1.1);
            }
            pb.line_to(pa.right(), pa.bottom());
            pb.close();
            if let Some(fill_path) = pb.finish() {
                let stops = vec![
                    GradientStop::new(0.0, sk_color(col.alpha(col.a * 0.35))),
                    GradientStop::new(1.0, sk_color(col.alpha(0.0))),
                ];
                if let Some(shader) = LinearGradient::new(
                    tiny_skia::Point::from_xy(pa.x, pa.y),
                    tiny_skia::Point::from_xy(pa.x, pa.bottom()),
                    stops,
                    SpreadMode::Pad,
                    Transform::identity(),
                ) {
                    let paint = Paint { shader, anti_alias: true, ..Paint::default() };
                    pm.fill_path(&fill_path, &paint, FillRule::Winding, Transform::identity(), mask.as_ref());
                }
            }
        }

        let mut pb = PathBuilder::new();
        let p0 = pt(0);
        pb.move_to(p0.0, p0.1);
        for i in 1..values.len() {
            let (a0, a1) = (pt(i - 1), pt(i));
            let mx = (a0.0 + a1.0) * 0.5;
            pb.cubic_to(mx, a0.1, mx, a1.1, a1.0, a1.1);
        }
        if let Some(line_path) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color(sk_color(col));
            paint.anti_alias = true;
            let stroke = Stroke {
                width: width * self.scale,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            pm.stroke_path(&line_path, &paint, &stroke, Transform::identity(), mask.as_ref());
        }
    }

    pub fn text(&self, s: &str, a: Rect, t: TextStyle) {
        if let Some(cut) = self.shared.cut.borrow_mut().as_mut() {
            let (w, h) = self.shared.measure(s, t.size, t.weight, t.wrap.then_some(a.w));
            if a.w > 0.0 && if t.wrap { h > a.h + 1.5 } else { w > a.w + 1.5 } {
                cut.insert(s.to_string());
            }
        }
        if s.is_empty() || a.w <= 0.0 || t.color.a <= 0.0 || !self.sees(a) {
            return;
        }
        let pa = self.to_px(a);
        let size_px = t.size * self.scale;
        {
            let mut pm = self.pm.borrow_mut();
            let mask = self.build_clip_mask(pm.width(), pm.height());
            let icon_box = match t.align {
                Align::Left => rect(pa.x, pa.y, size_px * 1.15, pa.h),
                Align::Center => pa,
                Align::Right => rect(pa.right() - size_px * 1.15, pa.y, size_px * 1.15, pa.h),
            };
            if draw_weather_emoji(&mut pm.as_mut(), mask.as_ref(), s, icon_box, size_px) {
                return;
            }
        }

        let bank = self.shared.bank.borrow();
        let primary = &bank.pick(t.weight)[0];
        let ps = primary.as_scaled(px_scale(primary, size_px));
        let ascent = ps.ascent();
        let descent = ps.descent();
        let lh = (ps.height() + ps.line_gap()).max(size_px * 1.26);

        let lines: Vec<String> = if t.wrap {
            let max_lines = ((pa.h / lh).floor() as usize).max(1);
            let mut v = self.shared.wrap_lines(&bank, s, size_px, t.weight, pa.w);
            if v.len() > max_lines {
                v.truncate(max_lines);
            }
            v
        } else {
            vec![self.trim_ellipsis(&bank, s, size_px, t.weight, pa.w)]
        };

        let clip = self.seen_px();
        let clip_l = clip.0.max(pa.x.floor() as i32);
        let clip_t = clip.1.max((pa.y - size_px * 0.35).floor() as i32);
        let clip_r = clip.2.min((pa.right() + 2.0).ceil() as i32);
        let clip_b = clip.3.min((pa.bottom() + size_px * 0.35).ceil() as i32);

        let mut pm = self.pm.borrow_mut();
        let pw = pm.width() as i32;
        let ph = pm.height() as i32;
        let buf = pm.data_mut();

        let cr = (t.color.r.clamp(0.0, 1.0) * 255.0).round();
        let cg = (t.color.g.clamp(0.0, 1.0) * 255.0).round();
        let cb = (t.color.b.clamp(0.0, 1.0) * 255.0).round();
        let ca = t.color.a.clamp(0.0, 1.0);

        for (line_idx, line) in lines.iter().enumerate() {
            let lw = self.shared.line_width(&bank, line, size_px, t.weight);
            let start_x = match t.align {
                Align::Left => pa.x,
                Align::Center => pa.x + (pa.w - lw) * 0.5,
                Align::Right => pa.right() - lw,
            };
            let baseline_y = if t.wrap {
                pa.y + ascent + line_idx as f32 * lh
            } else {
                pa.cy() + (ascent + descent) * 0.5
            };

            let mut pen_x = start_x;
            let mut prev = None;
            for ch in line.chars() {
                let (adv, (font, gid)) = self.shared.advance_char(&bank, ch, size_px, t.weight, prev);
                let sf = font.as_scaled(px_scale(font, size_px));
                let glyph_x = if ch.is_ascii_digit() {
                    let natural = sf.h_advance(gid);
                    pen_x + (adv - natural) * 0.5
                } else {
                    if let Some((pf, pg)) = prev {
                        if std::ptr::eq(pf, font) {
                            pen_x += sf.kern(pg, gid);
                        }
                    }
                    pen_x
                };
                let glyph = gid.with_scale_and_position(px_scale(font, size_px), point(glyph_x, baseline_y));
                if let Some(outlined) = font.outline_glyph(glyph) {
                    let bb = outlined.px_bounds();
                    let bx = bb.min.x as i32;
                    let by = bb.min.y as i32;
                    outlined.draw(|gx, gy, cov| {
                        let px = bx + gx as i32;
                        let py = by + gy as i32;
                        if px < 0 || py < 0 || px >= pw || py >= ph || px < clip_l || px >= clip_r || py < clip_t || py >= clip_b {
                            return;
                        }
                        let alpha = cov * ca;
                        if alpha <= 0.002 {
                            return;
                        }
                        let idx = ((py * pw + px) * 4) as usize;
                        let inv = 1.0 - alpha;
                        buf[idx] = (cr * alpha + buf[idx] as f32 * inv).round().clamp(0.0, 255.0) as u8;
                        buf[idx + 1] = (cg * alpha + buf[idx + 1] as f32 * inv).round().clamp(0.0, 255.0) as u8;
                        buf[idx + 2] = (cb * alpha + buf[idx + 2] as f32 * inv).round().clamp(0.0, 255.0) as u8;
                        buf[idx + 3] = (255.0 * alpha + buf[idx + 3] as f32 * inv).round().clamp(0.0, 255.0) as u8;
                    });
                }
                pen_x = if ch.is_ascii_digit() { pen_x + adv } else { glyph_x + sf.h_advance(gid) };
                prev = Some((font, gid));
            }
        }
    }

    fn trim_ellipsis(&self, bank: &FontBank, s: &str, size_px: f32, weight: u16, max_w: f32) -> String {
        let single: String = s.chars().map(|c| if c == '\n' { ' ' } else { c }).collect();
        if self.shared.line_width(bank, &single, size_px, weight) <= max_w + 1.0 {
            return single;
        }
        let ell = "…";
        let ell_w = self.shared.line_width(bank, ell, size_px, weight);
        if max_w <= ell_w {
            return String::new();
        }
        let target = max_w - ell_w;
        let mut out = String::new();
        let mut w = 0.0;
        let mut prev = None;
        for ch in single.chars() {
            let (adv, cur) = self.shared.advance_char(bank, ch, size_px, weight, prev);
            if w + adv > target {
                break;
            }
            out.push(ch);
            w += adv;
            prev = Some(cur);
        }
        out.push('…');
        out
    }

    pub fn measure(&self, s: &str, size: f32, weight: u16) -> f32 {
        self.shared.measure(s, size, weight, None).0
    }

    pub fn height(&self, s: &str, size: f32, weight: u16, w: f32) -> f32 {
        self.shared.measure(s, size, weight, Some(w)).1
    }

    pub fn icon(&self, glyph: char, a: Rect, size: f32, col: Color) {
        if !self.sees(a) || col.a <= 0.0 {
            return;
        }
        let pa = self.to_px(a);
        let mut pm = self.pm.borrow_mut();
        let mask = self.build_clip_mask(pm.width(), pm.height());
        draw_icon(&mut pm.as_mut(), mask.as_ref(), glyph, pa, size * self.scale, col);
    }

    pub fn image(&self, b: &Bitmap, a: Rect, radius: f32, opacity: f32) {
        if !self.sees(a) || b.w == 0 || b.h == 0 || a.w <= 0.0 || a.h <= 0.0 || opacity <= 0.0 {
            return;
        }
        let pa = self.to_px(a);
        let k = (pa.w / b.w as f32).max(pa.h / b.h as f32);
        let (sw, sh) = (b.w as f32 * k, b.h as f32 * k);
        let src_origin = (pa.cx() - sw * 0.5, pa.cy() - sh * 0.5);
        self.blit_bitmap(b, pa, src_origin, k, radius * self.scale, opacity.clamp(0.0, 1.0));
    }

    pub fn image_fit(&self, b: &Bitmap, a: Rect, opacity: f32) {
        if !self.sees(a) || b.w == 0 || b.h == 0 || a.w <= 0.0 || a.h <= 0.0 || opacity <= 0.0 {
            return;
        }
        let pa = self.to_px(a);
        let k = (pa.w / b.w as f32).min(pa.h / b.h as f32);
        let dest = pa.center(b.w as f32 * k, b.h as f32 * k);
        self.blit_bitmap(b, dest, (dest.x, dest.y), k, 0.0, opacity.clamp(0.0, 1.0));
    }

    /// High-quality anti-aliased blitter with area box-filtering when downscaling and bilinear filtering when upscaling,
    /// plus smooth SDF rounded-corner alpha masking.
    fn blit_bitmap(&self, b: &Bitmap, dest: Rect, src_origin: (f32, f32), scale_k: f32, radius_px: f32, opacity: f32) {
        let clip = self.seen_px();
        let mut pm = self.pm.borrow_mut();
        let pw = pm.width() as i32;
        let ph = pm.height() as i32;
        let x0 = (dest.x.floor() as i32).max(clip.0).max(0);
        let y0 = (dest.y.floor() as i32).max(clip.1).max(0);
        let x1 = (dest.right().ceil() as i32).min(clip.2).min(pw);
        let y1 = (dest.bottom().ceil() as i32).min(clip.3).min(ph);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let rad = radius_px.clamp(0.0, dest.w.min(dest.h) * 0.5);
        let (cx, cy) = (dest.cx(), dest.cy());
        let (hw, hh) = (dest.w * 0.5, dest.h * 0.5);
        let inv_k = 1.0 / scale_k.max(1e-5);
        let dst = pm.data_mut();

        for py in y0..y1 {
            let fy = py as f32 + 0.5;
            for px in x0..x1 {
                let fx = px as f32 + 0.5;
                // Smooth SDF coverage for rounded rectangle bounds:
                let dx = (fx - cx).abs() - (hw - rad);
                let dy = (fy - cy).abs() - (hh - rad);
                let sdf = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - rad;
                let edge_cov = (0.5 - sdf).clamp(0.0, 1.0);
                if edge_cov <= 0.002 {
                    continue;
                }
                let sx_center = (fx - src_origin.0) * inv_k;
                let sy_center = (fy - src_origin.1) * inv_k;
                let [sr, sg, sb, sa] = if inv_k > 1.35 {
                    sample_area(b, sx_center, sy_center, inv_k)
                } else {
                    sample_bilinear(b, sx_center - 0.5, sy_center - 0.5)
                };
                let w_alpha = edge_cov * opacity;
                let pr = sr * w_alpha;
                let pg = sg * w_alpha;
                let pb = sb * w_alpha;
                let pa = sa * w_alpha;
                if pa <= 0.002 {
                    continue;
                }
                let idx = ((py * pw + px) * 4) as usize;
                let inv_a = 1.0 - pa / 255.0;
                dst[idx] = (pr + dst[idx] as f32 * inv_a).round().clamp(0.0, 255.0) as u8;
                dst[idx + 1] = (pg + dst[idx + 1] as f32 * inv_a).round().clamp(0.0, 255.0) as u8;
                dst[idx + 2] = (pb + dst[idx + 2] as f32 * inv_a).round().clamp(0.0, 255.0) as u8;
                dst[idx + 3] = (pa + dst[idx + 3] as f32 * inv_a).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    pub fn inner(&mut self, r: Rect, draw: impl FnOnce(&mut Painter)) {
        let origin = (self.origin.0 + r.x * self.scale, self.origin.1 + r.y * self.scale);
        let mut child = Painter::new(self.pm, self.shared, origin, self.scale, (r.w, r.h));
        child.seen = self.seen.offset(-r.x, -r.y);
        child.clips = self.clips.iter().map(|c| c.offset(-r.x, -r.y)).collect();
        draw(&mut child);
    }

    pub fn clip(&mut self, a: Rect) {
        self.clips.push(self.seen);
        let s = self.seen;
        let (x, y) = (s.x.max(a.x), s.y.max(a.y));
        self.seen = rect(x, y, (s.right().min(a.right()) - x).max(0.0), (s.bottom().min(a.bottom()) - y).max(0.0));
    }

    pub fn unclip(&mut self) {
        if let Some(s) = self.clips.pop() {
            self.seen = s;
        }
    }
}

fn sample_bilinear(b: &Bitmap, sx: f32, sy: f32) -> [f32; 4] {
    let x0 = sx.floor() as i32;
    let y0 = sy.floor() as i32;
    let tx = sx - x0 as f32;
    let ty = sy - y0 as f32;
    let fetch = |x: i32, y: i32| -> [f32; 4] {
        let cx = x.clamp(0, b.w as i32 - 1) as u32;
        let cy = y.clamp(0, b.h as i32 - 1) as u32;
        let i = ((cy * b.w + cx) * 4) as usize;
        [b.rgba[i] as f32, b.rgba[i + 1] as f32, b.rgba[i + 2] as f32, b.rgba[i + 3] as f32]
    };
    let p00 = fetch(x0, y0);
    let p10 = fetch(x0 + 1, y0);
    let p01 = fetch(x0, y0 + 1);
    let p11 = fetch(x0 + 1, y0 + 1);
    let mut out = [0.0; 4];
    for c in 0..4 {
        let top = p00[c] * (1.0 - tx) + p10[c] * tx;
        let bot = p01[c] * (1.0 - tx) + p11[c] * tx;
        out[c] = top * (1.0 - ty) + bot * ty;
    }
    out
}

fn sample_area(b: &Bitmap, cx: f32, cy: f32, span: f32) -> [f32; 4] {
    let half = (span * 0.5).min(8.0);
    let x0 = (cx - half).floor().max(0.0) as u32;
    let y0 = (cy - half).floor().max(0.0) as u32;
    let x1 = ((cx + half).ceil() as u32).min(b.w);
    let y1 = ((cy + half).ceil() as u32).min(b.h);
    if x0 >= x1 || y0 >= y1 {
        return sample_bilinear(b, cx - 0.5, cy - 0.5);
    }
    let mut sum = [0.0f32; 4];
    let mut count = 0.0f32;
    for y in y0..y1 {
        let row = (y * b.w) as usize;
        for x in x0..x1 {
            let i = (row + x as usize) * 4;
            sum[0] += b.rgba[i] as f32;
            sum[1] += b.rgba[i + 1] as f32;
            sum[2] += b.rgba[i + 2] as f32;
            sum[3] += b.rgba[i + 3] as f32;
            count += 1.0;
        }
    }
    [sum[0] / count, sum[1] / count, sum[2] / count, sum[3] / count]
}
