//! Carrier waves, icon click squash & launch hops, and radial click blooms.
use crate::icons::rounded_rect_path;
use smooth_motion::{Animated, Spring};
use smooth_shapes::color::Color;
use smooth_shapes::Rect;
use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};
use tiny_skia::{
    FillRule, GradientStop, Mask, Paint, PathBuilder, PixmapMut, RadialGradient, SpreadMode,
    Transform,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Away {
    pub x: f32,
    pub y: f32,
    pub scale: f32,
}

/// Carries an island in from the screen edge and back out again.
pub struct Carrier {
    ox: RefCell<Animated>,
    oy: RefCell<Animated>,
    scale: RefCell<Animated>,
    hidden: Cell<bool>,
}

impl Carrier {
    pub fn new() -> Self {
        Self {
            ox: RefCell::new(Animated::new(0.0)),
            oy: RefCell::new(Animated::new(0.0)),
            scale: RefCell::new(Animated::new(1.0)),
            hidden: Cell::new(false),
        }
    }

    pub fn stow(&self, away: Away) {
        self.hidden.set(true);
        self.ox.borrow_mut().set(away.x);
        self.oy.borrow_mut().set(away.y);
        self.scale.borrow_mut().set(away.scale);
    }

    pub fn enter(&self, from: Away, spring: Option<Spring>) {
        let now = Instant::now();
        if self.hidden.replace(false) {
            self.ox.borrow_mut().set(from.x);
            self.oy.borrow_mut().set(from.y);
            self.scale.borrow_mut().set(from.scale);
        }
        self.ox.borrow_mut().go(now, 0.0, spring);
        self.oy.borrow_mut().go(now, 0.0, spring);
        self.scale.borrow_mut().go(now, 1.0, spring);
    }

    pub fn leave(&self, to: Away, spring: Option<Spring>) {
        let now = Instant::now();
        self.hidden.set(true);
        self.ox.borrow_mut().go(now, to.x, spring);
        self.oy.borrow_mut().go(now, to.y, spring);
        self.scale.borrow_mut().go(now, to.scale, spring);
    }

    pub fn sample(&self, now: Instant) -> (f32, f32, f32, bool) {
        let ox = self.ox.borrow();
        let oy = self.oy.borrow();
        let sc = self.scale.borrow();
        let moving = !ox.settled(now) || !oy.settled(now) || !sc.settled(now);
        (ox.value(now), oy.value(now), sc.value(now), moving)
    }
}

/// Hop animation keyframe evaluator for an app icon (`(dy, scale_x, scale_y, active)`).
#[derive(Clone, Copy)]
pub struct Hop {
    pub start: Instant,
    pub duration: Duration,
    pub height: f32,
}

impl Hop {
    pub fn sample(&self, now: Instant) -> (f32, f32, f32, bool) {
        if self.duration.is_zero() {
            return (0.0, 1.0, 1.0, false);
        }
        let t = ((now.saturating_duration_since(self.start)).as_secs_f32() / self.duration.as_secs_f32()).clamp(0.0, 1.0);
        if t >= 1.0 {
            return (0.0, 1.0, 1.0, false);
        }
        let dy = if t < 0.08 {
            0.0
        } else if t < 0.36 {
            let u = (t - 0.08) / 0.28;
            -self.height * (1.0 - (1.0 - u).powi(2))
        } else if t < 0.64 {
            let u = (t - 0.36) / 0.28;
            -self.height * (1.0 - u * u)
        } else if t < 0.80 {
            let u = (t - 0.64) / 0.16;
            -self.height * 0.16 * (1.0 - (1.0 - u).powi(2))
        } else {
            let u = (t - 0.80) / 0.20;
            -self.height * 0.16 * (1.0 - u * u)
        };
        let (sx, sy) = if t < 0.12 {
            (1.06, 0.90)
        } else if t < 0.36 {
            (0.96, 1.05)
        } else if t < 0.68 {
            (1.0, 1.0)
        } else if t < 0.80 {
            (1.07, 0.91)
        } else {
            let u = (t - 0.80) / 0.20;
            (1.07 - 0.07 * u, 0.91 + 0.09 * u)
        };
        (dy, sx, sy, true)
    }
}

/// Radial click ripple clipped to a button's rounded rectangle.
#[derive(Clone, Copy)]
pub struct Bloom {
    pub bounds: Rect, // physical pixels
    pub radius: f32,
    pub at: (f32, f32),
    pub col: Color,
    pub start: Instant,
    pub duration: Duration,
}

impl Bloom {
    pub fn draw(&self, pm: &mut PixmapMut, now: Instant) -> bool {
        if self.duration.is_zero() {
            return false;
        }
        let t = (now.saturating_duration_since(self.start).as_secs_f32() / self.duration.as_secs_f32()).clamp(0.0, 1.0);
        if t >= 1.0 {
            return false;
        }
        let r = self.bounds;
        let max_reach = (self.at.0 - r.x).max(r.right() - self.at.0).hypot((self.at.1 - r.y).max(r.bottom() - self.at.1)) * 1.35;
        let cur_reach = max_reach * (0.12 + 0.88 * (1.0 - (1.0 - t).powi(3)));
        let alpha = if t < 0.15 {
            0.7 + 0.3 * (t / 0.15)
        } else {
            1.0 - ((t - 0.15) / 0.85)
        };
        let col = self.col.alpha(self.col.a * alpha);
        let sk = |c: Color| {
            tiny_skia::Color::from_rgba(c.r.clamp(0.0, 1.0), c.g.clamp(0.0, 1.0), c.b.clamp(0.0, 1.0), c.a.clamp(0.0, 1.0))
                .unwrap_or(tiny_skia::Color::TRANSPARENT)
        };
        let Some(clip_path) = rounded_rect_path(r, self.radius) else { return false };
        let mut mask = Mask::new(pm.width(), pm.height());
        if let Some(m) = &mut mask {
            m.fill_path(&clip_path, FillRule::Winding, true, Transform::identity());
        }
        let center = tiny_skia::Point::from_xy(self.at.0, self.at.1);
        let stops = vec![
            GradientStop::new(0.0, sk(col)),
            GradientStop::new(0.35, sk(col.alpha(col.a * 0.62))),
            GradientStop::new(0.7, sk(col.alpha(col.a * 0.18))),
            GradientStop::new(1.0, sk(col.alpha(0.0))),
        ];
        if let Some(shader) = RadialGradient::new(center, center, cur_reach.max(1.0), stops, SpreadMode::Pad, Transform::identity()) {
            if let Some(cpath) = PathBuilder::from_circle(self.at.0, self.at.1, cur_reach.max(1.0)) {
                let paint = Paint { shader, anti_alias: true, ..Paint::default() };
                pm.fill_path(&cpath, &paint, FillRule::Winding, Transform::identity(), mask.as_ref());
            }
        }
        true
    }
}
