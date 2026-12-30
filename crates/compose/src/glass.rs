//! Glass container with spring-animated shape `(px, py, w, h, radius)` and drop shadow, backdrop, tint & rim.
use crate::icons::rounded_rect_path;
use crate::painter::Bitmap;
use smooth_motion::{Animated, Spring};
use smooth_shapes::color::{Color, Palette};
use smooth_shapes::{rect, Rect};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};
use tiny_skia::{
    FillRule, GradientStop, LinearGradient, Paint, Pixmap, PixmapMut, SpreadMode, Stroke,
    Transform,
};

#[derive(Clone)]
pub enum Backdrop {
    Live(Option<Rc<Bitmap>>),
    Wallpaper(Rc<Bitmap>),
    Solid,
}

#[derive(Clone)]
pub struct GlassStyle {
    pub backdrop: Backdrop,
    pub shadow_strength: f32,
    pub scale: f32,
}

impl GlassStyle {
    pub fn new(backdrop: Backdrop, scale: f32, shadow_strength: f32) -> GlassStyle {
        GlassStyle { backdrop, shadow_strength, scale }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub rect: Rect,
    pub radius: f32,
}

#[derive(Clone, Copy)]
struct FadeAnim {
    from: f32,
    to: f32,
    start: Instant,
    duration: Duration,
}

impl FadeAnim {
    fn value(&self, now: Instant) -> (f32, bool) {
        if now < self.start {
            return (self.from, true);
        }
        if self.duration.is_zero() {
            return (self.to, false);
        }
        let t = ((now - self.start).as_secs_f32() / self.duration.as_secs_f32()).clamp(0.0, 1.0);
        let smooth = t * t * (3.0 - 2.0 * t);
        (self.from + (self.to - self.from) * smooth, t < 1.0)
    }
}

pub struct Glass {
    anchor: Cell<(f32, f32)>,
    values: RefCell<[Animated; 5]>, // [px, py, w, h, radius] in physical pixels
    visible: Cell<bool>,
    pressed: Cell<bool>,
    lifted: Cell<f32>,
    press_scale: RefCell<Animated>,
    opacity: Cell<f32>,
    fade: RefCell<Option<FadeAnim>>,
}

impl Glass {
    pub fn new() -> Self {
        Self {
            anchor: Cell::new((0.0, 0.0)),
            values: RefCell::new([Animated::new(0.0); 5]),
            visible: Cell::new(false),
            pressed: Cell::new(false),
            lifted: Cell::new(0.0),
            press_scale: RefCell::new(Animated::new(1.0)),
            opacity: Cell::new(0.0),
            fade: RefCell::new(None),
        }
    }

    pub fn visible(&self) -> bool {
        self.visible.get()
    }

    pub fn set_anchor(&self, ax: f32, ay: f32) {
        let now = Instant::now();
        let (old_ax, old_ay) = self.anchor.get();
        if (old_ax - ax).abs() > 1e-4 || (old_ay - ay).abs() > 1e-4 {
            let mut v = self.values.borrow_mut();
            let w = v[2].value(now);
            let h = v[3].value(now);
            let left = v[0].value(now) - w * old_ax;
            let top = v[1].value(now) - h * old_ay;
            v[0].set(left + w * ax);
            v[1].set(top + h * ay);
            self.anchor.set((ax, ay));
        }
    }

    /// Put the glass immediately at `s` (physical pixels) or animate via `spring`.
    pub fn reshape(&self, s: Shape, anchor: (f32, f32), spring: Option<Spring>, fade_in: Duration) {
        let now = Instant::now();
        let was_visible = self.visible.replace(true);
        if !was_visible {
            self.anchor.set(anchor);
            let mut v = self.values.borrow_mut();
            v[0].set(s.rect.x + s.rect.w * anchor.0);
            v[1].set(s.rect.y + s.rect.h * anchor.1);
            v[2].set(s.rect.w);
            v[3].set(s.rect.h);
            v[4].set(s.radius);
            if fade_in.is_zero() {
                self.opacity.set(1.0);
                *self.fade.borrow_mut() = None;
            } else {
                self.opacity.set(0.0);
                *self.fade.borrow_mut() = Some(FadeAnim { from: 0.0, to: 1.0, start: now, duration: fade_in });
            }
            return;
        }
        self.set_anchor(anchor.0, anchor.1);
        let targets = [
            s.rect.x + s.rect.w * anchor.0,
            s.rect.y + s.rect.h * anchor.1,
            s.rect.w,
            s.rect.h,
            s.radius,
        ];
        let mut v = self.values.borrow_mut();
        for (anim, target) in v.iter_mut().zip(targets) {
            anim.go(now, target, spring);
        }
        if self.opacity.get() < 1.0 && self.fade.borrow().as_ref().is_none_or(|f| f.to < 1.0) {
            *self.fade.borrow_mut() = Some(FadeAnim {
                from: self.opacity.get(),
                to: 1.0,
                start: now,
                duration: fade_in.max(Duration::from_millis(80)),
            });
        }
    }

    pub fn hide(&self, fade_out: Duration) {
        let now = Instant::now();
        if !self.visible.get() {
            return;
        }
        if fade_out.is_zero() {
            self.visible.set(false);
            self.opacity.set(0.0);
            *self.fade.borrow_mut() = None;
        } else {
            let cur = self.current_opacity(now);
            *self.fade.borrow_mut() = Some(FadeAnim { from: cur, to: 0.0, start: now, duration: fade_out });
        }
    }

    pub fn press(&self, down: bool, spring: Option<Spring>) {
        if self.pressed.replace(down) == down {
            return;
        }
        self.update_scale(spring);
    }

    pub fn lift(&self, by: f32, spring: Option<Spring>) {
        if (self.lifted.replace(by) - by).abs() < 1e-4 {
            return;
        }
        self.update_scale(spring);
    }

    fn update_scale(&self, spring: Option<Spring>) {
        let target = if self.pressed.get() { 0.965 } else { 1.0 + self.lifted.get() };
        let now = Instant::now();
        self.press_scale.borrow_mut().go(now, target, spring);
    }

    pub fn current_opacity(&self, now: Instant) -> f32 {
        let mut f = self.fade.borrow_mut();
        if let Some(anim) = *f {
            let (val, active) = anim.value(now);
            self.opacity.set(val);
            if !active {
                *f = None;
                if anim.to <= 0.001 {
                    self.visible.set(false);
                }
            }
            val
        } else {
            self.opacity.get()
        }
    }

    /// Current animated physical-pixel shape and whether any spring/fade is still moving.
    pub fn sample(&self, now: Instant) -> (Shape, f32, bool) {
        let mut moving = false;
        let v = self.values.borrow();
        let (ax, ay) = self.anchor.get();
        let px = v[0].value(now);
        let py = v[1].value(now);
        let w = v[2].value(now).max(1.0);
        let h = v[3].value(now).max(1.0);
        let r = v[4].value(now).max(0.0);
        if v.iter().any(|a| !a.settled(now)) {
            moving = true;
        }
        let sc_anim = self.press_scale.borrow();
        let sc = sc_anim.value(now);
        if !sc_anim.settled(now) {
            moving = true;
        }
        let op = self.current_opacity(now);
        if self.fade.borrow().is_some() {
            moving = true;
        }
        let base_x = px - w * ax;
        let base_y = py - h * ay;
        let sw = w * sc;
        let sh = h * sc;
        let rect = rect(base_x + (w - sw) * 0.5, base_y + (h - sh) * 0.5 - self.lifted.get() * 28.0, sw, sh);
        (Shape { rect, radius: r * sc }, op, moving)
    }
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

/// Composite a glass container + its painted content `Pixmap` onto `target` at physical rect `r`.
pub fn draw_glass(
    target: &mut PixmapMut,
    shape: Shape,
    opacity: f32,
    style: &GlassStyle,
    pal: &Palette,
    content: Option<&Pixmap>,
) {
    if opacity <= 0.003 || shape.rect.w <= 1.0 || shape.rect.h <= 1.0 {
        return;
    }
    let r = shape.rect;
    let radius = shape.radius.min(r.w * 0.5).min(r.h * 0.5);

    let wall_bmp = match &style.backdrop {
        Backdrop::Wallpaper(b) => Some(b.as_ref()),
        Backdrop::Live(Some(b)) => Some(b.as_ref()),
        Backdrop::Live(None) | Backdrop::Solid => None,
    };

    // 1. Single-pass analytical SDF drop shadow (bounded strictly to the island's shadow halo)
    if style.shadow_strength > 0.01 {
        let peak_a = (if pal.dark { 0.24 } else { 0.105 }) * style.shadow_strength * opacity;
        let spread = 24.0 * style.scale;
        let y_off = 5.0 * style.scale;
        let skip_inner = wall_bmp.is_some() && opacity >= 0.995;
        draw_sdf_shadow(target, r, radius, spread, y_off, peak_a, skip_inner);
    }

    let Some(gpath) = rounded_rect_path(r, radius) else { return };

    // 2. Backdrop (blurred wallpaper slice in screen coordinates, or solid base)
    if let Some(wb) = wall_bmp {
        blit_wallpaper_backdrop(target, wb, r, radius, opacity);
    } else {
        let mut paint = Paint::default();
        paint.set_color(sk_color(pal.solid.alpha(pal.solid.a * opacity)));
        paint.anti_alias = true;
        target.fill_path(&gpath, &paint, FillRule::Winding, Transform::identity(), None);
    }

    // 3. Vertical glass tint gradient (`pal.tint.0` -> `pal.tint.1`)
    let tint_alpha = if wall_bmp.is_some() { 1.0 } else { 0.92 };
    let stops = vec![
        GradientStop::new(0.0, sk_color(pal.tint.0.alpha(pal.tint.0.a * tint_alpha * opacity))),
        GradientStop::new(1.0, sk_color(pal.tint.1.alpha(pal.tint.1.a * tint_alpha * opacity))),
    ];
    if let Some(shader) = LinearGradient::new(
        tiny_skia::Point::from_xy(r.x, r.y),
        tiny_skia::Point::from_xy(r.x, r.bottom()),
        stops,
        SpreadMode::Pad,
        Transform::identity(),
    ) {
        let paint = Paint { shader, anti_alias: true, ..Paint::default() };
        target.fill_path(&gpath, &paint, FillRule::Winding, Transform::identity(), None);
    }

    // 4. Clipped content pixmap (zero allocations — bounded directly to `r`, no full-screen Mask!)
    if let Some(pm) = content {
        blit_clipped_pixmap(
            target,
            pm,
            r.x.round() as i32,
            r.y.round() as i32,
            r,
            radius,
            opacity,
        );
    }

    // 5. 1px specular rim gradient (`pal.rim` -> `pal.rim * 0.3`)
    let rim_rect = r.inset(0.5, 0.5);
    if let Some(rpath) = rounded_rect_path(rim_rect, (radius - 0.5).max(0.0)) {
        let rim_stops = vec![
            GradientStop::new(0.0, sk_color(pal.rim.alpha(pal.rim.a * opacity))),
            GradientStop::new(1.0, sk_color(pal.rim.alpha(pal.rim.a * 0.3 * opacity))),
        ];
        if let Some(shader) = LinearGradient::new(
            tiny_skia::Point::from_xy(r.x, r.y),
            tiny_skia::Point::from_xy(r.x, r.bottom()),
            rim_stops,
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            let paint = Paint { shader, anti_alias: true, ..Paint::default() };
            let stroke = Stroke { width: 1.0 * style.scale.max(1.0), ..Stroke::default() };
            target.stroke_path(&rpath, &paint, &stroke, Transform::identity(), None);
        }
    }
}

fn draw_sdf_shadow(
    target: &mut PixmapMut,
    r: Rect,
    radius: f32,
    spread: f32,
    y_off: f32,
    peak_alpha: f32,
    skip_inner: bool,
) {
    if peak_alpha <= 0.002 || spread <= 0.5 {
        return;
    }
    let tw = target.width() as i32;
    let th = target.height() as i32;
    let x0 = ((r.x - spread).floor() as i32).max(0);
    let y0 = ((r.y - spread + y_off).floor() as i32).max(0);
    let x1 = ((r.right() + spread).ceil() as i32).min(tw);
    let y1 = ((r.bottom() + spread + y_off).ceil() as i32).min(th);
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    let (cx, cy) = (r.cx(), r.cy() + y_off);
    let (hw, hh) = (r.w * 0.5, r.h * 0.5);
    let (icx, icy) = (r.cx(), r.cy());
    let inner_w = (hw - radius - 1.0).max(0.0);
    let inner_h = (hh - radius - 1.0).max(0.0);
    let inv_spread = 1.0 / spread;
    let dst = target.data_mut();

    for py in y0..y1 {
        let fy = py as f32 + 0.5;
        let in_y = skip_inner && (fy - icy).abs() <= inner_h;
        let dy = (fy - cy).abs() - (hh - radius);
        let row_base = (py * tw) as usize;
        for px in x0..x1 {
            let fx = px as f32 + 0.5;
            if in_y && (fx - icx).abs() <= inner_w {
                continue;
            }
            let dx = (fx - cx).abs() - (hw - radius);
            let sdf = if dx > 0.0 && dy > 0.0 {
                dx.hypot(dy) - radius
            } else {
                dx.max(dy) - radius
            };
            if sdf >= spread {
                continue;
            }
            let norm = (1.0 - sdf.max(0.0) * inv_spread).clamp(0.0, 1.0);
            let a = peak_alpha * norm * norm * norm;
            let a_u32 = (a * 256.0) as u32;
            if a_u32 == 0 {
                continue;
            }
            let di = (row_base + px as usize) * 4;
            let inv = 256 - a_u32.min(256);
            dst[di] = ((dst[di] as u32 * inv) >> 8) as u8;
            dst[di + 1] = ((dst[di + 1] as u32 * inv) >> 8) as u8;
            dst[di + 2] = ((dst[di + 2] as u32 * inv) >> 8) as u8;
            dst[di + 3] = (a_u32.min(255) + ((dst[di + 3] as u32 * inv) >> 8)).min(255) as u8;
        }
    }
}

/// Composite a premultiplied RGBA `src` pixmap onto `target` at `(dst_x, dst_y)`, clipped smoothly to rounded rect `clip`!
pub fn blit_clipped_pixmap(
    target: &mut PixmapMut,
    src: &Pixmap,
    dst_x: i32,
    dst_y: i32,
    clip: Rect,
    radius: f32,
    opacity: f32,
) {
    if opacity <= 0.002 || clip.w <= 0.5 || clip.h <= 0.5 {
        return;
    }
    let tw = target.width() as i32;
    let th = target.height() as i32;
    let sw = src.width() as i32;
    let sh = src.height() as i32;

    let x0 = dst_x.max(clip.x.floor() as i32).max(0);
    let y0 = dst_y.max(clip.y.floor() as i32).max(0);
    let x1 = (dst_x + sw).min(clip.right().ceil() as i32).min(tw);
    let y1 = (dst_y + sh).min(clip.bottom().ceil() as i32).min(th);
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    let rad = radius.clamp(0.0, clip.w.min(clip.h) * 0.5);
    let (cx, cy) = (clip.cx(), clip.cy());
    let (hw, hh) = (clip.w * 0.5, clip.h * 0.5);
    let flat_w = (hw - rad - 0.6).max(0.0);
    let flat_h = (hh - rad - 0.6).max(0.0);
    let op = opacity.clamp(0.0, 1.0);

    let sdata = src.data();
    let dst = target.data_mut();

    for py in y0..y1 {
        let sy = py - dst_y;
        let fy = py as f32 + 0.5;
        let dy_abs = (fy - cy).abs();
        let flat_y = dy_abs <= flat_h;
        let dy = dy_abs - (hh - rad);
        let s_row = (sy * sw) as usize;
        let d_row = (py * tw) as usize;

        for px in x0..x1 {
            let sx = px - dst_x;
            let si = (s_row + sx as usize) * 4;
            let sa = sdata[si + 3];
            if sa == 0 {
                continue;
            }
            let fx = px as f32 + 0.5;
            let dx_abs = (fx - cx).abs();
            let cov = if flat_y && dx_abs <= flat_w {
                op
            } else {
                let dx = dx_abs - (hw - rad);
                let sdf = if dx > 0.0 && dy > 0.0 {
                    dx.hypot(dy) - rad
                } else {
                    dx.max(dy) - rad
                };
                let c = (0.5 - sdf).clamp(0.0, 1.0) * op;
                if c <= 0.002 {
                    continue;
                }
                c
            };

            let di = (d_row + px as usize) * 4;
            if cov >= 0.998 {
                if sa == 255 {
                    dst[di..di + 4].copy_from_slice(&sdata[si..si + 4]);
                } else {
                    let inv = 256 - sa as u32;
                    dst[di] = (sdata[si] as u32 + ((dst[di] as u32 * inv) >> 8)).min(255) as u8;
                    dst[di + 1] = (sdata[si + 1] as u32 + ((dst[di + 1] as u32 * inv) >> 8)).min(255) as u8;
                    dst[di + 2] = (sdata[si + 2] as u32 + ((dst[di + 2] as u32 * inv) >> 8)).min(255) as u8;
                    dst[di + 3] = (sa as u32 + ((dst[di + 3] as u32 * inv) >> 8)).min(255) as u8;
                }
            } else {
                let scale256 = (cov * 256.0).round() as u32;
                let pr = (sdata[si] as u32 * scale256) >> 8;
                let pg = (sdata[si + 1] as u32 * scale256) >> 8;
                let pb = (sdata[si + 2] as u32 * scale256) >> 8;
                let pa = (sa as u32 * scale256) >> 8;
                let inv = 256 - pa.min(256);
                dst[di] = (pr + ((dst[di] as u32 * inv) >> 8)).min(255) as u8;
                dst[di + 1] = (pg + ((dst[di + 1] as u32 * inv) >> 8)).min(255) as u8;
                dst[di + 2] = (pb + ((dst[di + 2] as u32 * inv) >> 8)).min(255) as u8;
                dst[di + 3] = (pa + ((dst[di + 3] as u32 * inv) >> 8)).min(255) as u8;
            }
        }
    }
}

fn blit_wallpaper_backdrop(target: &mut PixmapMut, wb: &Bitmap, r: Rect, radius: f32, opacity: f32) {
    if wb.w == 0 || wb.h == 0 {
        return;
    }
    let tw = target.width() as i32;
    let th = target.height() as i32;
    let x0 = (r.x.floor() as i32).max(0);
    let y0 = (r.y.floor() as i32).max(0);
    let x1 = (r.right().ceil() as i32).min(tw);
    let y1 = (r.bottom().ceil() as i32).min(th);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let kx = wb.w as f32 / tw.max(1) as f32;
    let ky = wb.h as f32 / th.max(1) as f32;
    let (cx, cy) = (r.cx(), r.cy());
    let (hw, hh) = (r.w * 0.5, r.h * 0.5);
    let dst = target.data_mut();
    for py in y0..y1 {
        let fy = py as f32 + 0.5;
        let sy = ((fy * ky) as u32).min(wb.h - 1);
        for px in x0..x1 {
            let fx = px as f32 + 0.5;
            let dx = (fx - cx).abs() - (hw - radius);
            let dy = (fy - cy).abs() - (hh - radius);
            let sdf = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius;
            let cov = (0.5 - sdf).clamp(0.0, 1.0) * opacity;
            if cov <= 0.002 {
                continue;
            }
            let sx = ((fx * kx) as u32).min(wb.w - 1);
            let si = ((sy * wb.w + sx) * 4) as usize;
            let di = ((py * tw + px) * 4) as usize;
            let inv = 1.0 - cov;
            dst[di] = (wb.rgba[si] as f32 * cov + dst[di] as f32 * inv).round() as u8;
            dst[di + 1] = (wb.rgba[si + 1] as f32 * cov + dst[di + 1] as f32 * inv).round() as u8;
            dst[di + 2] = (wb.rgba[si + 2] as f32 * cov + dst[di + 2] as f32 * inv).round() as u8;
            dst[di + 3] = (255.0 * cov + dst[di + 3] as f32 * inv).round() as u8;
        }
    }
}
