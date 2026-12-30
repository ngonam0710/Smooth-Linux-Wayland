//! A piece of glass together with its cached content, scrollable body, sprites, hover/focus rings, and click blooms.
use crate::state::{State, What};
use crate::ui::{draw_sprite, Ctx, Drawn, Out, Role, Spot, Ui};
use crate::views;
use smooth_compose::glass::{blit_clipped_pixmap, draw_glass, Glass, GlassStyle, Shape};
use smooth_compose::icons::rounded_rect_path;
use smooth_compose::parts::{Caret, Frame, Lens, Wave};
use smooth_compose::play::{Bloom, Hop};
use smooth_compose::{Bitmap, Gfx, Layer, Painter};
use smooth_core::color::rgb;
use smooth_core::{rect, Rect};
use smooth_motion::{Motion, Spring};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tiny_skia::{FillRule, Paint, Pixmap, PixmapMut, PixmapPaint, Transform};

pub const GROWTH: f32 = 1.38;
pub const LEAP: f32 = 14.0;
pub const STEP: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Poke {
    Down,
    Up,
    Hop(f32),
    Dip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Chrome(usize),
    Body(usize),
}

pub struct Cx<'a> {
    pub gfx: &'a Rc<Gfx>,
    pub st: &'a State,
    pub motion: Motion,
    pub ctx: Ctx,
    pub scale: f32,
    pub lens: &'a Lens,
}

pub struct Surface {
    pub what: What,
    pub glass: Glass,
    pub logical_rect: Rect, // target logical rect on the monitor
    pub anchor: (f32, f32),
    chrome: Layer,
    body_layer: Layer,
    pub out: Out,
    pub body_out: Out,
    pub scroll: f32,
    scroll_anim: smooth_motion::Animated,
    scroll_thumb_until: Option<Instant>,
    hover: Frame,
    body_hover: Frame,
    ring: Frame,
    body_ring: Frame,
    hovered: Option<Place>,
    caret: Caret,
    pub wave: Wave,
    hops: HashMap<String, Hop>,
    pressed_pic: Option<String>,
    blooms: Vec<Bloom>,
    painted_size: (f32, f32),
    painted_scale: f32,
}

impl Surface {
    pub fn new(cx: &Cx, what: What, initial: Rect, anchor: (f32, f32), fade_in: Duration) -> Self {
        let glass = Glass::new();
        let rad = views::radius(&what, initial.h) * cx.scale;
        let phys = px(initial, cx.scale);
        glass.reshape(Shape { rect: phys, radius: rad }, anchor, None, fade_in);
        let chrome = cx.gfx.layer().expect("chrome layer");
        let body_layer = cx.gfx.layer().expect("body layer");
        let mut s = Surface {
            what,
            glass,
            logical_rect: initial,
            anchor,
            chrome,
            body_layer,
            out: Out::default(),
            body_out: Out::default(),
            scroll: 0.0,
            scroll_anim: smooth_motion::Animated::new(0.0),
            scroll_thumb_until: None,
            hover: Frame::new(0.0, cx.st.pal.glow),
            body_hover: Frame::new(0.0, cx.st.pal.glow),
            ring: Frame::new(2.0, cx.st.pal.accent),
            body_ring: Frame::new(2.0, cx.st.pal.accent),
            hovered: None,
            caret: Caret::new(),
            wave: Wave::new(),
            hops: HashMap::new(),
            pressed_pic: None,
            blooms: Vec::new(),
            painted_size: (0.0, 0.0),
            painted_scale: 0.0,
        };
        s.paint(cx, true);
        s
    }

    pub fn place(&mut self, cx: &Cx, what: What, target: Rect, anchor: (f32, f32), spring: Option<Spring>, dirty: u32) {
        let changed_what = self.what != what;
        let size_changed = (self.painted_size.0 - target.w).abs() > 0.5
            || (self.painted_size.1 - target.h).abs() > 0.5
            || (self.painted_scale - cx.scale).abs() > 0.01;
        if changed_what {
            self.what = what;
            self.scroll = 0.0;
            self.scroll_anim.set(0.0);
            self.hovered = None;
            self.hover.hide();
            self.body_hover.hide();
        }
        self.logical_rect = target;
        self.anchor = anchor;
        let rad = views::radius(&self.what, target.h) * cx.scale;
        self.glass.reshape(
            Shape { rect: px(target, cx.scale), radius: rad },
            anchor,
            spring,
            cx.motion.content_in(),
        );
        let topics = views::topics(&self.what);
        if changed_what || size_changed || (dirty & topics) != 0 || dirty == views::topic::ALL {
            self.paint(cx, true);
        }
    }

    pub fn paint(&mut self, cx: &Cx, _force: bool) {
        let (w, h) = (self.logical_rect.w.max(1.0), self.logical_rect.h.max(1.0));
        self.hover.set_color(cx.st.pal.glow);
        self.body_hover.set_color(cx.st.pal.glow);
        self.ring.set_color(cx.st.pal.accent);
        self.body_ring.set_color(cx.st.pal.accent);

        let mut chrome_out = Out::default();
        let _ = self.chrome.paint(w, h, cx.scale, |p| {
            let mut ui = Ui::new(p, cx.st, cx.ctx);
            views::draw(&mut ui, &self.what);
            chrome_out = ui.out;
        });

        if let Some((r, rad)) = chrome_out.ring {
            self.ring.go(r, rad, cx.motion.follow());
        } else {
            self.ring.hide();
        }
        if chrome_out.caret.is_some() {
            self.caret.touch();
        }

        let mut b_out = Out::default();
        if let Some((area, total_h)) = chrome_out.body {
            let max_scroll = (total_h - area.h).max(0.0);
            if self.scroll > max_scroll {
                self.scroll = max_scroll;
                self.scroll_anim.set(self.scroll);
            }
            let capped_h = total_h.clamp(1.0, 4800.0);
            let _ = self.body_layer.paint(area.w.max(1.0), capped_h, cx.scale, |p| {
                let mut ui = Ui::new(p, cx.st, cx.ctx);
                views::body(&mut ui, &self.what);
                b_out = ui.out;
            });
            if let Some((r, rad)) = b_out.ring {
                self.body_ring.go(r, rad, cx.motion.follow());
                self.ensure_visible(area.h, total_h, r, cx.motion.follow());
            } else {
                self.body_ring.hide();
            }
            if b_out.caret.is_some() {
                self.caret.touch();
            }
        } else {
            self.body_ring.hide();
        }

        self.out = chrome_out;
        self.body_out = b_out;
        self.painted_size = (w, h);
        self.painted_scale = cx.scale;
    }

    fn ensure_visible(&mut self, view_h: f32, total_h: f32, r: Rect, spring: Option<Spring>) {
        const EDGE: f32 = 20.0;
        let limit = (total_h - view_h).max(0.0);
        let next = if r.y < 48.0 {
            0.0
        } else if r.y - EDGE < self.scroll {
            (r.y - EDGE).clamp(0.0, limit)
        } else if r.bottom() + EDGE > self.scroll + view_h {
            (r.bottom() + EDGE - view_h).clamp(0.0, limit)
        } else {
            return;
        };
        self.scroll = next;
        self.scroll_anim.go(Instant::now(), next, spring.map(|s| Spring::new(s.omega, 1.0)));
        self.scroll_thumb_until = Some(Instant::now() + Duration::from_millis(900));
    }

    pub fn scroll_by(&mut self, delta: f32, motion: Motion) -> bool {
        let Some((area, total_h)) = self.out.body else { return false };
        let limit = (total_h - area.h).max(0.0);
        if limit <= 0.5 {
            return false;
        }
        let next = (self.scroll + delta).clamp(0.0, limit);
        if (next - self.scroll).abs() < 0.1 {
            return false;
        }
        self.scroll = next;
        let sp = motion.follow().map(|s| Spring::new(s.omega * 1.15, 1.0));
        self.scroll_anim.go(Instant::now(), next, sp);
        self.scroll_thumb_until = Some(Instant::now() + Duration::from_millis(950));
        true
    }

    /// Hit-test a monitor-logical point `(mx, my)`. Returns `(Place, Spot)` and local surface coordinates.
    pub fn hit(&self, mx: f32, my: f32) -> Option<(Place, Spot, Rect)> {
        if !self.glass.visible() || !self.logical_rect.contains(mx, my) {
            return None;
        }
        let lx = mx - self.logical_rect.x;
        let ly = my - self.logical_rect.y;
        let cur_scroll = self.scroll_anim.value(Instant::now());

        if let Some((area, _)) = self.out.body {
            if area.contains(lx, ly) {
                let bx = lx - area.x;
                let by = ly - area.y + cur_scroll;
                for (i, s) in self.body_out.spots.iter().enumerate().rev() {
                    if s.r.contains(bx, by) {
                        let screen_r = s.r.offset(self.logical_rect.x + area.x, self.logical_rect.y + area.y - cur_scroll);
                        return Some((Place::Body(i), s.clone(), screen_r));
                    }
                }
            }
        }
        for (i, s) in self.out.spots.iter().enumerate().rev() {
            if s.r.contains(lx, ly) {
                let screen_r = s.r.offset(self.logical_rect.x, self.logical_rect.y);
                return Some((Place::Chrome(i), s.clone(), screen_r));
            }
        }
        None
    }

    pub fn update_hover(&mut self, mx: f32, my: f32, motion: Motion) -> (Option<String>, bool) {
        let hit = self.hit(mx, my);
        let next_place = hit.as_ref().map(|(pl, _, _)| *pl);
        let changed = next_place != self.hovered;
        if changed {
            self.hovered = next_place;
            match &hit {
                Some((Place::Chrome(_), spot, _)) => {
                    self.body_hover.hide();
                    if let Some(rad) = spot.glow {
                        self.hover.go(spot.r, rad, motion.follow());
                    } else {
                        self.hover.hide();
                    }
                }
                Some((Place::Body(_), spot, _)) => {
                    self.hover.hide();
                    if let Some(rad) = spot.glow {
                        self.body_hover.go(spot.r, rad, motion.follow());
                    } else {
                        self.body_hover.hide();
                    }
                }
                None => {
                    self.hover.hide();
                    self.body_hover.hide();
                }
            }
        }
        (hit.and_then(|(_, s, _)| s.tip), changed)
    }

    pub fn clear_hover(&mut self) -> bool {
        if self.hovered.take().is_some() {
            self.hover.hide();
            self.body_hover.hide();
            true
        } else {
            false
        }
    }

    /// Conservative physical-pixel bounding box `(x0, y0, x1, y1)` covering this surface, its drop shadow, and icon lens/hops.
    pub fn paint_bounds(&self, scale: f32, carrier: (f32, f32, f32), now: Instant) -> Option<(i32, i32, i32, i32)> {
        if !self.glass.visible() {
            return None;
        }
        let (mut shape, opacity, _) = self.glass.sample(now);
        if !self.glass.visible() || opacity <= 0.002 {
            return None;
        }
        let (cox, coy, csc) = carrier;
        if cox.abs() > 0.01 || coy.abs() > 0.01 || (csc - 1.0).abs() > 0.001 {
            let nw = shape.rect.w * csc;
            let nh = shape.rect.h * csc;
            shape.rect = rect(
                shape.rect.x + cox + (shape.rect.w - nw) * 0.5,
                shape.rect.y + coy + (shape.rect.h - nh) * 0.5,
                nw,
                nh,
            );
        }
        let pad_x = 32.0 * scale + 16.0;
        let pad_top = 38.0 * scale + 24.0;
        let pad_bot = 36.0 * scale + 20.0;
        Some((
            (shape.rect.x - pad_x).floor() as i32,
            (shape.rect.y - pad_top).floor() as i32,
            (shape.rect.right() + pad_x).ceil() as i32,
            (shape.rect.bottom() + pad_bot).ceil() as i32,
        ))
    }

    pub fn press_spot(&mut self, place: Option<Place>, mx: f32, my: f32, scale: f32, bloom_col: smooth_core::color::Color, motion: Motion) {
        self.pressed_pic = None;
        let Some(pl) = place else {
            self.hover.squeeze(0.0, motion.feedback());
            self.body_hover.squeeze(0.0, motion.feedback());
            return;
        };
        let spot = match pl {
            Place::Chrome(i) => self.out.spots.get(i),
            Place::Body(i) => self.body_out.spots.get(i),
        };
        let Some(spot) = spot else { return };
        if let Some(pic) = &spot.pic {
            self.pressed_pic = Some(pic.clone());
        }
        if spot.role != Role::Field {
            if let Some(rad) = spot.glow {
                let cur_scroll = self.scroll_anim.value(Instant::now());
                let local_r = match pl {
                    Place::Chrome(_) => spot.r.offset(self.logical_rect.x, self.logical_rect.y),
                    Place::Body(_) => {
                        let area = self.out.body.map_or(Rect::default(), |b| b.0);
                        spot.r.offset(self.logical_rect.x + area.x, self.logical_rect.y + area.y - cur_scroll)
                    }
                };
                self.blooms.push(Bloom {
                    bounds: px(local_r, scale),
                    radius: rad * scale,
                    at: (mx * scale, my * scale),
                    col: bloom_col,
                    start: Instant::now(),
                    duration: motion.bloom(),
                });
            }
        }
    }

    pub fn release_press(&mut self) {
        self.pressed_pic = None;
    }

    pub fn poke(&mut self, key: &str, p: Poke, motion: Motion) {
        match p {
            Poke::Down => self.pressed_pic = Some(key.to_string()),
            Poke::Up => {
                if self.pressed_pic.as_deref() == Some(key) {
                    self.pressed_pic = None;
                }
            }
            Poke::Hop(h) => {
                self.pressed_pic = None;
                self.hops.insert(
                    key.to_string(),
                    Hop {
                        start: Instant::now(),
                        duration: motion.hop(),
                        height: h,
                    },
                );
            }
            Poke::Dip => {
                self.pressed_pic = None;
                self.hops.insert(
                    key.to_string(),
                    Hop {
                        start: Instant::now(),
                        duration: Duration::from_millis(260),
                        height: -4.0,
                    },
                );
            }
        }
    }

    /// Composite this glass surface and all its dynamic overlays onto `target`. Returns `true` if still animating.
    pub fn composite(
        &mut self,
        target: &mut PixmapMut,
        cx: &Cx,
        style: &GlassStyle,
        carrier: (f32, f32, f32),
        now: Instant,
    ) -> bool {
        if !self.glass.visible() {
            return false;
        }
        let (mut shape, opacity, mut moving) = self.glass.sample(now);
        if !self.glass.visible() || opacity <= 0.003 {
            return moving;
        }
        let (cox, coy, csc) = carrier;
        if cox.abs() > 0.01 || coy.abs() > 0.01 || (csc - 1.0).abs() > 0.001 {
            let nw = shape.rect.w * csc;
            let nh = shape.rect.h * csc;
            shape.rect = rect(
                shape.rect.x + cox + (shape.rect.w - nw) * 0.5,
                shape.rect.y + coy + (shape.rect.h - nh) * 0.5,
                nw,
                nh,
            );
            shape.radius *= csc;
        }

        // Draw base glass + chrome pixmap
        {
            let chrome_pm = self.chrome.pixmap.borrow();
            draw_glass(target, shape, opacity, style, &cx.st.pal, chrome_pm.as_ref());
        }

        let ox = shape.rect.x;
        let oy = shape.rect.y;
        let k = cx.scale * csc;

        // Hover & selection rings in chrome
        if self.hover.draw(target, ox, oy, k, opacity, now) {
            moving = true;
        }
        if self.ring.draw(target, ox, oy, k, opacity, now) {
            moving = true;
        }

        // Scrollable body
        if let Some((area, total_h)) = self.out.body {
            let cur_scroll = self.scroll_anim.value(now);
            if !self.scroll_anim.settled(now) {
                moving = true;
            }
            let body_rect_px = rect(ox + area.x * k, oy + area.y * k, area.w * k, area.h * k);
            if let Some(body_pm) = self.body_layer.pixmap.borrow().as_ref() {
                blit_clipped_pixmap(
                    target,
                    body_pm,
                    body_rect_px.x.round() as i32,
                    (body_rect_px.y - cur_scroll * k).round() as i32,
                    body_rect_px,
                    6.0 * k,
                    opacity,
                );
            }
            let by_ox = ox + area.x * k;
            let by_oy = oy + (area.y - cur_scroll) * k;
            if self.body_hover.draw(target, by_ox, by_oy, k, opacity, now) {
                moving = true;
            }
            if self.body_ring.draw(target, by_ox, by_oy, k, opacity, now) {
                moving = true;
            }
            if let Some(cr) = self.body_out.caret {
                if self.caret.visible_at(now) {
                    fill_px_rect(
                        target,
                        rect(by_ox + cr.x * k, by_oy + cr.y * k, cr.w.max(1.5) * k, cr.h * k),
                        1.0 * k,
                        cx.st.pal.accent.alpha(opacity),
                    );
                }
            }
            // Scrollbar thumb when recently scrolled
            if let Some(until) = self.scroll_thumb_until {
                if now < until && total_h > area.h + 1.0 {
                    let rem = until.saturating_duration_since(now).as_secs_f32();
                    let ta = (rem / 0.3).clamp(0.0, 1.0) * opacity;
                    let limit = (total_h - area.h).max(1.0);
                    let th = (area.h * area.h / total_h).max(24.0);
                    let ty = (area.h - th) * (cur_scroll / limit).clamp(0.0, 1.0);
                    fill_px_rect(
                        target,
                        rect(body_rect_px.right() - 4.5 * k, body_rect_px.y + ty * k, 3.0 * k, th * k),
                        1.5 * k,
                        cx.st.pal.faint.alpha(cx.st.pal.faint.a * ta),
                    );
                    moving = true;
                } else {
                    self.scroll_thumb_until = None;
                }
            }
        }

        // Sprites (app icons, active dots, Start mark) with Lens magnification & Hop physics!
        if !self.out.sprites.is_empty() {
            let mut dead_hops = Vec::new();
            // Render sprites via a lightweight Painter view wrapping a small scratch or direct Painter on target!
            // Wrapping target isn't needed if we paint sprites directly with a small scratch Pixmap or direct blitting:
            let tw = target.width();
            let th = target.height();
            for sp in &self.out.sprites {
                let mut sr = sp.r;
                if sp.magnify && cx.st.cfg.bar.magnify {
                    let center_x = self.logical_rect.x + sr.cx();
                    let (mag, lens_moving) = cx.lens.scale_at(center_x, 96.0, GROWTH, now);
                    if lens_moving {
                        moving = true;
                    }
                    if (mag - 1.0).abs() > 0.002 {
                        let nw = sr.w * mag;
                        let nh = sr.h * mag;
                        sr = rect(sr.cx() - nw * 0.5, sr.bottom() - nh, nw, nh);
                    }
                }
                if self.pressed_pic.as_deref() == Some(sp.key.as_str()) {
                    sr = sr.inset(sr.w * 0.07, sr.h * 0.07);
                }
                if let Some(hop) = self.hops.get(&sp.key) {
                    let (dy, sx, sy, active) = hop.sample(now);
                    if active {
                        moving = true;
                        let nw = sr.w * sx;
                        let nh = sr.h * sy;
                        sr = rect(sr.cx() - nw * 0.5, sr.cy() - nh * 0.5 + dy, nw, nh);
                    } else {
                        dead_hops.push(sp.key.clone());
                    }
                }
                let pw = ((sr.w * k).ceil() as u32).max(2);
                let ph = ((sr.h * k).ceil() as u32).max(2);
                let dr = rect(ox + sr.x * k, oy + sr.y * k, sr.w * k, sr.h * k);
                if dr.right() > 0.0 && dr.x < tw as f32 && dr.bottom() > 0.0 && dr.y < th as f32 {
                    match &sp.draw {
                        Drawn::Dot(col) => {
                            fill_px_rect(target, dr, dr.h * 0.5, col.alpha(col.a * opacity));
                        }
                        Drawn::Mark => {
                            let c = &cx.st.pal;
                            let pop_coral = rgb(0xf472b6);
                            let pop_cyan = rgb(0x2dd4bf);
                            for (dx, dy) in [(-1.0f32, -1.0f32), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                                let s = dr.h * 0.28;
                                let gap = 1.0 * k;
                                let is_pop = dx > 0.0 && dy < 0.0;
                                let q = rect(
                                    dr.cx() + if dx < 0.0 { -s - gap } else { gap } + if is_pop { 0.8 * k } else { 0.0 },
                                    dr.cy() + if dy < 0.0 { -s - gap } else { gap } - if is_pop { 1.3 * k } else { 0.0 },
                                    s,
                                    s,
                                );
                                let col = if is_pop {
                                    pop_coral.mix(c.accent, 0.35)
                                } else if dx > 0.0 && dy > 0.0 {
                                    pop_cyan.mix(c.accent, 0.45)
                                } else if dx < 0.0 && dy < 0.0 {
                                    c.accent
                                } else {
                                    c.accent.mix(c.text, 0.55)
                                };
                                fill_px_rect(target, q, s * 0.38, col.alpha(col.a * opacity));
                            }
                        }
                        Drawn::Icon(bmp, icon_op) => {
                            blit_icon_direct(target, bmp, dr, icon_op * opacity);
                        }
                        Drawn::Letter(_) => {
                            if let Some(scratch) = Pixmap::new(pw, ph) {
                                let cell = RefCell::new(scratch);
                                {
                                    let p = Painter::new(&cell, &cx.gfx.shared, (0.0, 0.0), k, (sr.w, sr.h));
                                    draw_sprite(&p, &cx.st.pal, &sp.draw, rect(0.0, 0.0, sr.w, sr.h));
                                }
                                let painted = cell.into_inner();
                                let paint = PixmapPaint {
                                    opacity,
                                    blend_mode: tiny_skia::BlendMode::SourceOver,
                                    quality: tiny_skia::FilterQuality::Bilinear,
                                };
                                target.draw_pixmap(
                                    dr.x.round() as i32,
                                    dr.y.round() as i32,
                                    painted.as_ref(),
                                    &paint,
                                    Transform::identity(),
                                    None,
                                );
                            }
                        }
                    }
                }
            }
            for dh in dead_hops {
                self.hops.remove(&dh);
            }
        }

        // 5-bar animated music wave
        if let Some((wr, wcol)) = self.out.wave {
            let (bars, wave_moving) = self.wave.sample(now);
            if wave_moving || cx.st.track.as_ref().is_some_and(|t| t.playing) {
                moving = true;
            }
            let step = wr.w / 5.0;
            let bw = (step * 0.62).max(2.0);
            for (i, &lv) in bars.iter().enumerate() {
                let bh = (bw + (wr.h - bw) * lv).max(bw);
                let bx = wr.x + i as f32 * step + (step - bw) * 0.5;
                let by = wr.cy() - bh * 0.5;
                fill_px_rect(
                    target,
                    rect(ox + bx * k, oy + by * k, bw * k, bh * k),
                    bw * 0.5 * k,
                    wcol.alpha(wcol.a * opacity),
                );
            }
        }

        // Marquee text fallback
        if let Some((mr, ref text, tstyle)) = self.out.marquee {
            let pw = ((mr.w * k).ceil() as u32).max(2);
            let ph = ((mr.h * k).ceil() as u32).max(2);
            if let Some(scratch) = Pixmap::new(pw, ph) {
                let cell = RefCell::new(scratch);
                {
                    let p = Painter::new(&cell, &cx.gfx.shared, (0.0, 0.0), k, (mr.w, mr.h));
                    p.text(text, rect(0.0, 0.0, mr.w, mr.h), tstyle);
                }
                let painted = cell.into_inner();
                let paint = PixmapPaint {
                    opacity,
                    blend_mode: tiny_skia::BlendMode::SourceOver,
                    quality: tiny_skia::FilterQuality::Bilinear,
                };
                target.draw_pixmap((ox + mr.x * k).round() as i32, (oy + mr.y * k).round() as i32, painted.as_ref(), &paint, Transform::identity(), None);
            }
        }

        // Window switcher / window preview cards
        for (hwnd, tr_rect) in &self.out.thumbs {
            let pr = rect(ox + tr_rect.x * k, oy + tr_rect.y * k, tr_rect.w * k, tr_rect.h * k);
            fill_px_rect(target, pr, 10.0 * k, rgb(0x1b2238).alpha(0.55 * opacity));
            if let Some(app_id) = cx.st.owner.get(hwnd) {
                if let Some(bmp) = cx.st.icon(app_id) {
                    let side = (tr_rect.h * 0.48).clamp(28.0, 56.0);
                    let ir = tr_rect.center(side, side);
                    let pw = ((ir.w * k).ceil() as u32).max(2);
                    let ph = ((ir.h * k).ceil() as u32).max(2);
                    if let Some(scratch) = Pixmap::new(pw, ph) {
                        let cell = RefCell::new(scratch);
                        {
                            let p = Painter::new(&cell, &cx.gfx.shared, (0.0, 0.0), k, (ir.w, ir.h));
                            p.image_fit(&bmp, rect(0.0, 0.0, ir.w, ir.h), 1.0);
                        }
                        let painted = cell.into_inner();
                        let paint = PixmapPaint {
                            opacity,
                            blend_mode: tiny_skia::BlendMode::SourceOver,
                            quality: tiny_skia::FilterQuality::Bilinear,
                        };
                        target.draw_pixmap((ox + ir.x * k).round() as i32, (oy + ir.y * k).round() as i32, painted.as_ref(), &paint, Transform::identity(), None);
                    }
                }
            }
        }

        // Chrome caret
        if let Some(cr) = self.out.caret {
            if self.caret.visible_at(now) {
                fill_px_rect(
                    target,
                    rect(ox + cr.x * k, oy + cr.y * k, cr.w.max(1.5) * k, cr.h * k),
                    1.0 * k,
                    cx.st.pal.accent.alpha(opacity),
                );
            }
        }

        // Click radial light blooms
        self.blooms.retain(|b| {
            let alive = b.draw(target, now);
            if alive {
                moving = true;
            }
            alive
        });

        moving
    }
}

pub fn px(r: Rect, k: f32) -> Rect {
    let (x, y) = ((r.x * k).round(), (r.y * k).round());
    rect(x, y, (r.right() * k).round() - x, (r.bottom() * k).round() - y)
}

fn fill_px_rect(pm: &mut PixmapMut, r: Rect, radius: f32, col: smooth_core::color::Color) {
    if let Some(path) = rounded_rect_path(r, radius) {
        let mut paint = Paint::default();
        if let Some(c) = tiny_skia::Color::from_rgba(
            col.r.clamp(0.0, 1.0),
            col.g.clamp(0.0, 1.0),
            col.b.clamp(0.0, 1.0),
            col.a.clamp(0.0, 1.0),
        ) {
            paint.set_color(c);
            paint.anti_alias = true;
            pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }
}

/// Zero-allocation direct premultiplied icon blitter onto `target` with aspect-preserving fit and bilinear/box filtering.
fn blit_icon_direct(target: &mut PixmapMut, b: &Bitmap, area: Rect, opacity: f32) {
    if b.w == 0 || b.h == 0 || area.w <= 0.5 || area.h <= 0.5 || opacity <= 0.002 {
        return;
    }
    let scale_k = (area.w / b.w as f32).min(area.h / b.h as f32);
    if scale_k <= 1e-5 {
        return;
    }
    let dest = area.center(b.w as f32 * scale_k, b.h as f32 * scale_k);
    let tw = target.width() as i32;
    let th = target.height() as i32;
    let x0 = (dest.x.floor() as i32).max(0);
    let y0 = (dest.y.floor() as i32).max(0);
    let x1 = (dest.right().ceil() as i32).min(tw);
    let y1 = (dest.bottom().ceil() as i32).min(th);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let inv_k = 1.0 / scale_k;
    let op = opacity.clamp(0.0, 1.0);
    let dst = target.data_mut();

    for py in y0..y1 {
        let sy_center = (py as f32 + 0.5 - dest.y) * inv_k;
        let row_base = (py * tw) as usize;
        for px in x0..x1 {
            let sx_center = (px as f32 + 0.5 - dest.x) * inv_k;
            if sx_center < 0.0 || sy_center < 0.0 || sx_center > b.w as f32 || sy_center > b.h as f32 {
                continue;
            }
            let [sr, sg, sb, sa] = if inv_k > 1.35 {
                let half = (inv_k * 0.5).min(6.0);
                let bx0 = (sx_center - half).floor().max(0.0) as u32;
                let by0 = (sy_center - half).floor().max(0.0) as u32;
                let bx1 = ((sx_center + half).ceil() as u32).min(b.w);
                let by1 = ((sy_center + half).ceil() as u32).min(b.h);
                if bx0 < bx1 && by0 < by1 {
                    let mut sum = [0u32; 4];
                    for yy in by0..by1 {
                        let r_off = (yy * b.w) as usize;
                        for xx in bx0..bx1 {
                            let si = (r_off + xx as usize) * 4;
                            sum[0] += b.rgba[si] as u32;
                            sum[1] += b.rgba[si + 1] as u32;
                            sum[2] += b.rgba[si + 2] as u32;
                            sum[3] += b.rgba[si + 3] as u32;
                        }
                    }
                    let cnt = ((bx1 - bx0) * (by1 - by0)).max(1) as f32;
                    [sum[0] as f32 / cnt, sum[1] as f32 / cnt, sum[2] as f32 / cnt, sum[3] as f32 / cnt]
                } else {
                    continue;
                }
            } else {
                let sx = sx_center - 0.5;
                let sy = sy_center - 0.5;
                let ix0 = sx.floor() as i32;
                let iy0 = sy.floor() as i32;
                let tx = sx - ix0 as f32;
                let ty = sy - iy0 as f32;
                let fetch = |x: i32, y: i32| -> [f32; 4] {
                    let cx = x.clamp(0, b.w as i32 - 1) as u32;
                    let cy = y.clamp(0, b.h as i32 - 1) as u32;
                    let i = ((cy * b.w + cx) * 4) as usize;
                    [b.rgba[i] as f32, b.rgba[i + 1] as f32, b.rgba[i + 2] as f32, b.rgba[i + 3] as f32]
                };
                let p00 = fetch(ix0, iy0);
                let p10 = fetch(ix0 + 1, iy0);
                let p01 = fetch(ix0, iy0 + 1);
                let p11 = fetch(ix0 + 1, iy0 + 1);
                [
                    (p00[0] * (1.0 - tx) + p10[0] * tx) * (1.0 - ty) + (p01[0] * (1.0 - tx) + p11[0] * tx) * ty,
                    (p00[1] * (1.0 - tx) + p10[1] * tx) * (1.0 - ty) + (p01[1] * (1.0 - tx) + p11[1] * tx) * ty,
                    (p00[2] * (1.0 - tx) + p10[2] * tx) * (1.0 - ty) + (p01[2] * (1.0 - tx) + p11[2] * tx) * ty,
                    (p00[3] * (1.0 - tx) + p10[3] * tx) * (1.0 - ty) + (p01[3] * (1.0 - tx) + p11[3] * tx) * ty,
                ]
            };

            let pa = sa * op;
            if pa <= 0.5 {
                continue;
            }
            let di = (row_base + px as usize) * 4;
            let inv_a = 1.0 - (pa / 255.0).clamp(0.0, 1.0);
            dst[di] = (sr * op + dst[di] as f32 * inv_a).round().clamp(0.0, 255.0) as u8;
            dst[di + 1] = (sg * op + dst[di + 1] as f32 * inv_a).round().clamp(0.0, 255.0) as u8;
            dst[di + 2] = (sb * op + dst[di + 2] as f32 * inv_a).round().clamp(0.0, 255.0) as u8;
            dst[di + 3] = (pa + dst[di + 3] as f32 * inv_a).round().clamp(0.0, 255.0) as u8;
        }
    }
}
