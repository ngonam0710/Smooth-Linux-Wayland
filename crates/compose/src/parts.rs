//! Moving UI accents: gliding hover/selection `Frame`, blinking `Caret`, 5-bar music `Wave`, and app icon `Lens`.
use crate::icons::rounded_rect_path;
use smooth_motion::{Animated, Spring};
use smooth_shapes::color::Color;
use smooth_shapes::{rect, Rect};
use std::cell::{Cell, RefCell};
use std::time::Instant;
use tiny_skia::{FillRule, Paint, PixmapMut, Stroke, Transform};

fn sk_color(c: Color) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba(
        c.r.clamp(0.0, 1.0),
        c.g.clamp(0.0, 1.0),
        c.b.clamp(0.0, 1.0),
        c.a.clamp(0.0, 1.0),
    )
    .unwrap_or(tiny_skia::Color::TRANSPARENT)
}

/// Gliding rounded highlight (`line == 0.0`) or outline ring (`line > 0.0`).
pub struct Frame {
    line: f32,
    col: Cell<Color>,
    at: Cell<Option<Rect>>,
    radius: Cell<f32>,
    squeeze: Cell<f32>,
    coords: RefCell<[Animated; 4]>, // [x, y, w, h]
    visible: Cell<bool>,
}

impl Frame {
    pub fn new(line: f32, col: Color) -> Self {
        Self {
            line,
            col: Cell::new(col),
            at: Cell::new(None),
            radius: Cell::new(12.0),
            squeeze: Cell::new(0.0),
            coords: RefCell::new([Animated::new(0.0); 4]),
            visible: Cell::new(false),
        }
    }

    pub fn set_color(&self, col: Color) {
        self.col.set(col);
    }

    pub fn at(&self) -> Option<Rect> {
        self.at.get()
    }

    pub fn go(&self, r: Rect, radius: f32, spring: Option<Spring>) {
        let was = self.at.replace(Some(r));
        self.radius.set(radius);
        self.visible.set(true);
        if was == Some(r) {
            return;
        }
        let now = Instant::now();
        let mut c = self.coords.borrow_mut();
        let targets = [r.x, r.y, r.w, r.h];
        let sp = spring.filter(|_| was.is_some());
        for (a, t) in c.iter_mut().zip(targets) {
            a.go(now, t, sp);
        }
    }

    pub fn squeeze(&self, by: f32, spring: Option<Spring>) {
        self.squeeze.set(by);
        if let Some(r) = self.at.get() {
            if spring.is_some() {
                let inset = r.inset(by, by);
                let now = Instant::now();
                let mut c = self.coords.borrow_mut();
                for (a, t) in c.iter_mut().zip([inset.x, inset.y, inset.w, inset.h]) {
                    a.go(now, t, spring);
                }
            }
        }
    }

    pub fn hide(&self) {
        self.at.set(None);
        self.visible.set(false);
    }

    /// Draw onto `pm` with physical offset `(ox, oy)` and `scale`. Returns `true` if still animating.
    pub fn draw(&self, pm: &mut PixmapMut, ox: f32, oy: f32, scale: f32, opacity: f32, now: Instant) -> bool {
        if !self.visible.get() || opacity <= 0.003 {
            return false;
        }
        let c = self.coords.borrow();
        let r = rect(
            ox + c[0].value(now) * scale,
            oy + c[1].value(now) * scale,
            c[2].value(now) * scale,
            c[3].value(now) * scale,
        );
        let moving = c.iter().any(|a| !a.settled(now));
        let col = self.col.get();
        let col = col.alpha(col.a * opacity);
        let rad = self.radius.get() * scale;
        if self.line > 0.0 {
            let w = self.line * scale;
            let inset = r.inset(w * 0.5, w * 0.5);
            if let Some(path) = rounded_rect_path(inset, (rad - w * 0.5).max(0.0)) {
                let mut paint = Paint::default();
                paint.set_color(sk_color(col));
                paint.anti_alias = true;
                let st = Stroke { width: w, ..Stroke::default() };
                pm.stroke_path(&path, &paint, &st, Transform::identity(), None);
            }
        } else if let Some(path) = rounded_rect_path(r, rad) {
            let mut paint = Paint::default();
            paint.set_color(sk_color(col));
            paint.anti_alias = true;
            pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
        }
        moving
    }
}

/// Blinking caret in an active text field.
pub struct Caret {
    since: Cell<Instant>,
}

impl Caret {
    pub fn new() -> Self {
        Self { since: Cell::new(Instant::now()) }
    }

    pub fn touch(&self) {
        self.since.set(Instant::now());
    }

    pub fn visible_at(&self, now: Instant) -> bool {
        let ms = now.saturating_duration_since(self.since.get()).as_millis() % 1060;
        ms < 530
    }
}

/// 5-bar music wave equalizer inside the pill.
pub struct Wave {
    levels: RefCell<[Animated; 5]>,
}

impl Wave {
    pub fn new() -> Self {
        Self { levels: RefCell::new([Animated::new(0.25); 5]) }
    }

    pub fn set(&self, targets: &[f32; 5], now: Instant) {
        let sp = Some(Spring::new(26.0, 0.88));
        let mut l = self.levels.borrow_mut();
        for (a, t) in l.iter_mut().zip(targets) {
            a.go(now, t.clamp(0.08, 1.0), sp);
        }
    }

    pub fn sample(&self, now: Instant) -> ([f32; 5], bool) {
        let l = self.levels.borrow();
        let mut out = [0.0; 5];
        let mut moving = false;
        for i in 0..5 {
            out[i] = l[i].value(now).clamp(0.08, 1.0);
            if !l[i].settled(now) {
                moving = true;
            }
        }
        (out, moving)
    }
}

/// Pointer proximity magnification lens along the Apps island.
pub struct Lens {
    x: Cell<f32>,
    strength: RefCell<Animated>,
}

impl Lens {
    pub fn new() -> Self {
        Self {
            x: Cell::new(0.0),
            strength: RefCell::new(Animated::new(0.0)),
        }
    }

    pub fn follow(&self, x: f32) {
        self.x.set(x);
    }

    pub fn set_active(&self, active: bool, spring: Option<Spring>) {
        let target = if active { 1.0 } else { 0.0 };
        let now = Instant::now();
        self.strength.borrow_mut().go(now, target, spring);
    }

    /// Scale multiplier (`1.0..=max`) for an icon centred at `center_x` (logical coordinates).
    pub fn scale_at(&self, center_x: f32, reach: f32, max: f32, now: Instant) -> (f32, bool) {
        let s = self.strength.borrow();
        let k = s.value(now).clamp(0.0, 1.0);
        let moving = !s.settled(now);
        if k <= 0.001 || reach <= 0.0 {
            return (1.0, moving);
        }
        let near = (1.0 - ((center_x - self.x.get()).abs() / reach)).clamp(0.0, 1.0);
        let smooth = near * near * (3.0 - 2.0 * near);
        (1.0 + k * (max - 1.0) * smooth, moving)
    }
}
