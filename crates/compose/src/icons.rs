//! Crisp anti-aliased vector renderer for all Smooth Fluent UI glyphs (`ui::g`) and weather sky art.
use smooth_shapes::color::{rgb, Color};
use smooth_shapes::{rect, Rect};
use std::f32::consts::{FRAC_PI_2, PI, TAU};
use tiny_skia::{FillRule, LineCap, LineJoin, Mask, Paint, PathBuilder, PixmapMut, Stroke, Transform};

fn sk_color(c: Color) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba(
        c.r.clamp(0.0, 1.0),
        c.g.clamp(0.0, 1.0),
        c.b.clamp(0.0, 1.0),
        c.a.clamp(0.0, 1.0),
    )
    .unwrap_or(tiny_skia::Color::TRANSPARENT)
}

struct Pen<'a, 'b> {
    pm: &'a mut PixmapMut<'b>,
    mask: Option<&'a Mask>,
    cx: f32,
    cy: f32,
    u: f32, // 1 unit in [-10..10] icon space -> physical pixels
    col: Color,
}

impl<'a, 'b> Pen<'a, 'b> {
    fn x(&self, vx: f32) -> f32 {
        self.cx + vx * self.u
    }
    fn y(&self, vy: f32) -> f32 {
        self.cy + vy * self.u
    }
    fn paint(&self, col: Color) -> Paint<'static> {
        let mut p = Paint::default();
        p.set_color(sk_color(col));
        p.anti_alias = true;
        p
    }
    fn stroke_style(&self, w: f32) -> Stroke {
        Stroke {
            width: (w * self.u).max(1.1),
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            miter_limit: 2.0,
            dash: None,
        }
    }
    fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, w: f32) {
        self.line_c(x1, y1, x2, y2, w, self.col);
    }
    fn line_c(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, w: f32, col: Color) {
        let mut pb = PathBuilder::new();
        pb.move_to(self.x(x1), self.y(y1));
        pb.line_to(self.x(x2), self.y(y2));
        if let Some(path) = pb.finish() {
            let paint = self.paint(col);
            let st = self.stroke_style(w);
            self.pm.stroke_path(&path, &paint, &st, Transform::identity(), self.mask);
        }
    }
    fn poly(&mut self, pts: &[(f32, f32)], closed: bool, fill: bool, w: f32) {
        self.poly_c(pts, closed, fill, w, self.col);
    }
    fn poly_c(&mut self, pts: &[(f32, f32)], closed: bool, fill: bool, w: f32, col: Color) {
        if pts.is_empty() {
            return;
        }
        let mut pb = PathBuilder::new();
        pb.move_to(self.x(pts[0].0), self.y(pts[0].1));
        for &(px, py) in &pts[1..] {
            pb.line_to(self.x(px), self.y(py));
        }
        if closed {
            pb.close();
        }
        if let Some(path) = pb.finish() {
            let paint = self.paint(col);
            if fill {
                self.pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), self.mask);
            }
            if w > 0.0 {
                let st = self.stroke_style(w);
                self.pm.stroke_path(&path, &paint, &st, Transform::identity(), self.mask);
            }
        }
    }
    fn circle(&mut self, vx: f32, vy: f32, r: f32, fill: bool, w: f32) {
        self.circle_c(vx, vy, r, fill, w, self.col);
    }
    fn circle_c(&mut self, vx: f32, vy: f32, r: f32, fill: bool, w: f32, col: Color) {
        if let Some(path) = PathBuilder::from_circle(self.x(vx), self.y(vy), (r * self.u).max(0.5)) {
            let paint = self.paint(col);
            if fill {
                self.pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), self.mask);
            }
            if w > 0.0 {
                let st = self.stroke_style(w);
                self.pm.stroke_path(&path, &paint, &st, Transform::identity(), self.mask);
            }
        }
    }
    fn arc(&mut self, vx: f32, vy: f32, r: f32, a0: f32, a1: f32, w: f32) {
        self.arc_c(vx, vy, r, a0, a1, w, self.col);
    }
    fn arc_c(&mut self, vx: f32, vy: f32, r: f32, a0: f32, a1: f32, w: f32, col: Color) {
        let steps = (((a1 - a0).abs() / 0.22).ceil() as usize).max(4);
        let mut pb = PathBuilder::new();
        for i in 0..=steps {
            let t = a0 + (a1 - a0) * (i as f32 / steps as f32);
            let (px, py) = (self.x(vx + r * t.cos()), self.y(vy + r * t.sin()));
            if i == 0 {
                pb.move_to(px, py);
            } else {
                pb.line_to(px, py);
            }
        }
        if let Some(path) = pb.finish() {
            let paint = self.paint(col);
            let st = self.stroke_style(w);
            self.pm.stroke_path(&path, &paint, &st, Transform::identity(), self.mask);
        }
    }
    fn rrect(&mut self, vx: f32, vy: f32, vw: f32, vh: f32, r: f32, fill: bool, w: f32) {
        self.rrect_c(vx, vy, vw, vh, r, fill, w, self.col);
    }
    fn rrect_c(&mut self, vx: f32, vy: f32, vw: f32, vh: f32, r: f32, fill: bool, w: f32, col: Color) {
        if let Some(path) = rounded_rect_path(rect(self.x(vx), self.y(vy), vw * self.u, vh * self.u), r * self.u) {
            let paint = self.paint(col);
            if fill {
                self.pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), self.mask);
            }
            if w > 0.0 {
                let st = self.stroke_style(w);
                self.pm.stroke_path(&path, &paint, &st, Transform::identity(), self.mask);
            }
        }
    }
}

pub fn rounded_rect_path(a: Rect, radius: f32) -> Option<tiny_skia::Path> {
    if a.w <= 0.0 || a.h <= 0.0 {
        return None;
    }
    let r = radius.clamp(0.0, a.w.min(a.h) * 0.5);
    if r <= 0.25 {
        return Some(PathBuilder::from_rect(tiny_skia::Rect::from_xywh(a.x, a.y, a.w, a.h)?));
    }
    let k = 0.5522848 * r;
    let (l, t, ri, b) = (a.x, a.y, a.right(), a.bottom());
    let mut pb = PathBuilder::new();
    pb.move_to(l + r, t);
    pb.line_to(ri - r, t);
    pb.cubic_to(ri - r + k, t, ri, t + r - k, ri, t + r);
    pb.line_to(ri, b - r);
    pb.cubic_to(ri, b - r + k, ri - r + k, b, ri - r, b);
    pb.line_to(l + r, b);
    pb.cubic_to(l + r - k, b, l, b - r + k, l, b - r);
    pb.line_to(l, t + r);
    pb.cubic_to(l, t + r - k, l + r - k, t, l + r, t);
    pb.close();
    pb.finish()
}

/// Returns `true` if `s` is one of Smooth's weather sky emojis and was drawn as crisp vector art.
pub fn draw_weather_emoji(pm: &mut PixmapMut, mask: Option<&Mask>, s: &str, box_px: Rect, size_px: f32) -> bool {
    let kind = match s.trim() {
        "☀️" | "☀" => 0,
        "🌙" => 1,
        "⛅" => 2,
        "☁️" | "☁" => 3,
        "🌫️" | "🌫" => 4,
        "🌧️" | "🌧" => 5,
        "🌨️" | "🌨" => 6,
        "⛈️" | "⛈" => 7,
        _ => return false,
    };
    let sun = rgb(0xF59E0B);
    let moon = rgb(0xFBBF24);
    let cloud = rgb(0xCBD5E1);
    let cloud_back = rgb(0x94A3B8);
    let rain = rgb(0x3B82F6);
    let snow = rgb(0x38BDF8);
    let mut pen = Pen {
        pm,
        mask,
        cx: box_px.cx(),
        cy: box_px.cy(),
        u: size_px * 0.048,
        col: cloud,
    };
    let draw_cloud = |p: &mut Pen, dx: f32, dy: f32, k: f32, col: Color| {
        p.circle_c(dx - 3.6 * k, dy + 1.2 * k, 3.3 * k, true, 0.0, col);
        p.circle_c(dx + 0.2 * k, dy - 1.2 * k, 4.4 * k, true, 0.0, col);
        p.circle_c(dx + 4.3 * k, dy + 1.4 * k, 3.0 * k, true, 0.0, col);
        p.rrect_c(dx - 6.6 * k, dy + 0.6 * k, 13.6 * k, 3.9 * k, 1.9 * k, true, 0.0, col);
    };
    match kind {
        0 => {
            pen.circle_c(0.0, 0.0, 4.4, true, 0.0, sun);
            for i in 0..8 {
                let a = i as f32 * PI * 0.25;
                pen.line_c(5.9 * a.cos(), 5.9 * a.sin(), 8.1 * a.cos(), 8.1 * a.sin(), 1.5, sun);
            }
        }
        1 => {
            pen.arc_c(1.0, -0.5, 6.2, 0.55, 4.45, 2.6, moon);
            pen.circle_c(-4.5, -4.5, 0.8, true, 0.0, moon.alpha(0.75));
        }
        2 => {
            pen.circle_c(-2.8, -2.5, 3.5, true, 0.0, sun);
            for i in 0..6 {
                let a = -2.6 + i as f32 * 0.72;
                pen.line_c(-2.8 + 4.6 * a.cos(), -2.5 + 4.6 * a.sin(), -2.8 + 6.2 * a.cos(), -2.5 + 6.2 * a.sin(), 1.2, sun);
            }
            draw_cloud(&mut pen, 1.3, 1.8, 0.92, cloud);
        }
        3 => {
            draw_cloud(&mut pen, -1.2, -1.2, 0.75, cloud_back);
            draw_cloud(&mut pen, 0.8, 1.2, 0.98, cloud);
        }
        4 => {
            draw_cloud(&mut pen, 0.0, -2.2, 0.85, cloud_back);
            for (y, x0, x1) in [(3.5, -6.5, 6.5), (6.0, -5.0, 5.5), (8.3, -3.5, 4.0)] {
                pen.line_c(x0, y, x1, y, 1.4, cloud);
            }
        }
        5 => {
            draw_cloud(&mut pen, 0.0, -2.0, 0.92, cloud);
            for x in [-4.0, 0.0, 4.0] {
                pen.line_c(x, 3.6, x - 1.4, 7.6, 1.45, rain);
            }
        }
        6 => {
            draw_cloud(&mut pen, 0.0, -2.0, 0.92, cloud);
            for (x, y) in [(-4.0, 5.4), (0.0, 7.2), (4.0, 5.4)] {
                pen.circle_c(x, y, 1.15, true, 0.0, snow);
            }
        }
        _ => {
            draw_cloud(&mut pen, 0.0, -2.3, 0.92, cloud_back);
            pen.poly_c(&[(0.8, 1.8), (-1.8, 5.5), (0.6, 5.5), (-1.0, 9.0)], false, false, 1.55, sun);
            pen.line_c(-4.6, 3.8, -5.6, 6.8, 1.3, rain);
            pen.line_c(4.6, 3.8, 3.6, 6.8, 1.3, rain);
        }
    }
    true
}

/// Draw a Smooth Fluent glyph (`\u{E700}..\u{F8FF}`) centred in `box_px` at `size_px` physical pixels.
pub fn draw_icon(pm: &mut PixmapMut, mask: Option<&Mask>, glyph: char, box_px: Rect, size_px: f32, col: Color) {
    if col.a <= 0.0 || size_px <= 1.0 {
        return;
    }
    let mut p = Pen {
        pm,
        mask,
        cx: box_px.cx(),
        cy: box_px.cy(),
        u: size_px * 0.05, // [-10..10] -> size_px
        col,
    };
    let w = 1.65;

    // Battery & Charging ranges first:
    let battery_idx = ['\u{E850}', '\u{E851}', '\u{E852}', '\u{E853}', '\u{E854}', '\u{E855}', '\u{E856}', '\u{E857}', '\u{E858}', '\u{E859}', '\u{E83F}']
        .iter()
        .position(|&c| c == glyph);
    let charging_idx = ['\u{E85A}', '\u{E85B}', '\u{E85C}', '\u{E85D}', '\u{E85E}', '\u{E85F}', '\u{E860}', '\u{E861}', '\u{E862}', '\u{E83E}', '\u{EA93}']
        .iter()
        .position(|&c| c == glyph);
    if let Some(level) = battery_idx.or(charging_idx) {
        p.rrect(-8.5, -4.6, 15.2, 9.2, 2.2, false, 1.45);
        p.rrect(6.9, -2.1, 1.8, 4.2, 0.8, true, 0.0);
        let frac = (level as f32 / 10.0).clamp(0.0, 1.0);
        if frac > 0.04 {
            p.rrect(-6.5, -2.7, 11.2 * frac, 5.4, 1.1, true, 0.0);
        }
        if charging_idx.is_some() {
            p.poly(&[(0.2, -5.6), (-2.3, -0.3), (0.3, -0.3), (-1.4, 5.6)], false, false, 1.45);
        }
        return;
    }

    // Wi-Fi 0..4 bars:
    if let Some(bars) = ['\u{EB5E}', '\u{E872}', '\u{E873}', '\u{E874}', '\u{E701}'].iter().position(|&c| c == glyph) {
        let dim = col.alpha(col.a * 0.28);
        p.circle_c(0.0, 5.6, 1.45, true, 0.0, if bars >= 1 { col } else { dim });
        for (idx, r) in [(2, 4.2), (3, 7.2), (4, 10.2)] {
            p.arc_c(0.0, 5.6, r, -PI * 0.77, -PI * 0.23, 1.6, if bars >= idx { col } else { dim });
        }
        if bars == 0 {
            p.line(-7.2, -6.5, 7.2, 6.8, 1.5);
        }
        return;
    }

    // Volume 0..3 waves:
    if let Some(waves) = ['\u{E992}', '\u{E993}', '\u{E994}', '\u{E995}'].iter().position(|&c| c == glyph) {
        p.poly(&[(-7.6, -2.5), (-4.4, -2.5), (-0.6, -6.0), (-0.6, 6.0), (-4.4, 2.5), (-7.6, 2.5)], true, true, 0.0);
        for (idx, r) in [(1, 3.3), (2, 5.8), (3, 8.3)] {
            if waves >= idx {
                p.arc(-0.3, 0.0, r, -0.72, 0.72, 1.55);
            }
        }
        return;
    }

    match glyph {
        '\u{E713}' => {
            // SETTINGS (gear)
            p.circle(0.0, 0.0, 3.1, false, 1.65);
            p.circle(0.0, 0.0, 6.4, false, 1.5);
            for i in 0..8 {
                let a = i as f32 * PI * 0.25;
                p.line(6.1 * a.cos(), 6.1 * a.sin(), 8.2 * a.cos(), 8.2 * a.sin(), 1.9);
            }
        }
        '\u{E721}' => {
            // SEARCH
            p.circle(-1.4, -1.4, 5.3, false, w);
            p.line(2.5, 2.5, 7.5, 7.5, 1.9);
        }
        '\u{E72C}' => {
            // REFRESH
            p.arc(0.0, 0.0, 6.6, -2.5, 2.7, w);
            p.poly(&[(2.4, -6.8), (6.7, -6.2), (5.5, -2.0)], false, false, w);
        }
        '\u{E839}' => {
            // ETHERNET
            p.rrect(-3.0, -7.8, 6.0, 4.2, 1.0, false, 1.5);
            p.line(0.0, -3.6, 0.0, 1.2, 1.5);
            p.line(-6.2, 1.2, 6.2, 1.2, 1.5);
            p.line(-5.0, 1.2, -5.0, 3.6, 1.5);
            p.line(5.0, 1.2, 5.0, 3.6, 1.5);
            p.rrect(-7.6, 3.6, 5.2, 4.0, 1.0, false, 1.5);
            p.rrect(2.4, 3.6, 5.2, 4.0, 1.0, false, 1.5);
        }
        '\u{F384}' => {
            // OFFLINE
            p.circle(0.0, 0.0, 6.8, false, 1.45);
            p.line(-7.5, -7.5, 7.5, 7.5, 1.7);
        }
        '\u{E702}' => {
            // BLUETOOTH
            p.poly(&[(-3.6, -4.4), (4.2, 3.8), (0.0, 7.8), (0.0, -7.8), (4.2, -3.8), (-3.6, 4.4)], false, false, 1.6);
        }
        '\u{E74F}' => {
            // MUTE
            p.poly(&[(-7.8, -2.5), (-4.6, -2.5), (-0.8, -6.0), (-0.8, 6.0), (-4.6, 2.5), (-7.8, 2.5)], true, true, 0.0);
            p.line(2.4, -2.8, 7.4, 2.8, 1.65);
            p.line(7.4, -2.8, 2.4, 2.8, 1.65);
        }
        '\u{E7E8}' => {
            // POWER
            p.arc(0.0, 0.6, 6.6, -0.95, PI + 0.95, 1.75);
            p.line(0.0, -7.8, 0.0, -0.4, 1.85);
        }
        '\u{E72E}' => {
            // LOCK
            p.rrect(-5.8, -1.0, 11.6, 8.6, 2.0, false, 1.6);
            p.arc(0.0, -3.2, 3.6, PI, TAU, 1.6);
            p.line(-3.6, -3.2, -3.6, -1.0, 1.6);
            p.line(3.6, -3.2, 3.6, -1.0, 1.6);
            p.circle(0.0, 3.2, 1.2, true, 0.0);
        }
        '\u{E708}' | '\u{F08C}' => {
            // MOON / NIGHT
            p.arc(1.8, -0.6, 6.4, 0.62, 4.35, 2.1);
            if glyph == '\u{F08C}' {
                p.circle(-4.6, -4.4, 1.1, true, 0.0);
            }
        }
        '\u{E777}' => {
            // RESTART
            p.arc(0.0, 0.0, 6.6, -0.5, 4.2, w);
            p.poly(&[(-6.6, -1.6), (-6.6, -6.2), (-2.0, -5.0)], false, false, w);
        }
        '\u{F3B1}' => {
            // SIGN_OUT
            p.poly(&[(-1.5, -7.0), (-6.8, -7.0), (-6.8, 7.0), (-1.5, 7.0)], false, false, 1.6);
            p.line(-2.2, 0.0, 7.2, 0.0, 1.65);
            p.poly(&[(3.6, -3.6), (7.4, 0.0), (3.6, 3.6)], false, false, 1.65);
        }
        '\u{F5B0}' => {
            // PLAY
            p.poly(&[(-4.2, -6.4), (6.4, 0.0), (-4.2, 6.4)], true, true, 1.0);
        }
        '\u{F8AE}' => {
            // PAUSE
            p.rrect(-5.4, -6.2, 3.4, 12.4, 1.4, true, 0.0);
            p.rrect(2.0, -6.2, 3.4, 12.4, 1.4, true, 0.0);
        }
        '\u{F8AD}' => {
            // NEXT
            p.poly(&[(-6.2, -5.6), (2.2, 0.0), (-6.2, 5.6)], true, true, 0.8);
            p.rrect(4.0, -5.8, 2.3, 11.6, 1.1, true, 0.0);
        }
        '\u{F8AC}' => {
            // PREV
            p.poly(&[(6.2, -5.6), (-2.2, 0.0), (6.2, 5.6)], true, true, 0.8);
            p.rrect(-6.3, -5.8, 2.3, 11.6, 1.1, true, 0.0);
        }
        '\u{EA8F}' => {
            // BELL
            p.arc(0.0, -1.5, 4.6, PI, TAU, 1.6);
            p.line(-4.6, -1.5, -5.8, 3.6, 1.6);
            p.line(4.6, -1.5, 5.8, 3.6, 1.6);
            p.line(-6.6, 3.6, 6.6, 3.6, 1.65);
            p.arc(0.0, 5.2, 1.9, 0.15, PI - 0.15, 1.5);
        }
        '\u{E787}' => {
            // CALENDAR
            p.rrect(-6.8, -5.6, 13.6, 12.8, 2.2, false, 1.55);
            p.line(-6.6, -1.6, 6.6, -1.6, 1.4);
            p.line(-3.4, -7.6, -3.4, -4.4, 1.6);
            p.line(3.4, -7.6, 3.4, -4.4, 1.6);
            p.circle(-2.6, 2.2, 1.0, true, 0.0);
            p.circle(2.6, 2.2, 1.0, true, 0.0);
        }
        '\u{E710}' => {
            // ADD
            p.line(-6.2, 0.0, 6.2, 0.0, 1.85);
            p.line(0.0, -6.2, 0.0, 6.2, 1.85);
        }
        '\u{E896}' => {
            // DOWNLOAD
            p.line(0.0, -7.2, 0.0, 2.8, 1.7);
            p.poly(&[(-4.0, -0.8), (0.0, 3.2), (4.0, -0.8)], false, false, 1.7);
            p.poly(&[(-6.6, 3.8), (-6.6, 6.8), (6.6, 6.8), (6.6, 3.8)], false, false, 1.6);
        }
        '\u{E74D}' => {
            // DELETE
            p.line(-6.6, -4.6, 6.6, -4.6, 1.6);
            p.line(-2.4, -6.8, 2.4, -6.8, 1.6);
            p.rrect(-5.0, -4.4, 10.0, 11.6, 1.8, false, 1.55);
            p.line(-1.8, -1.4, -1.8, 4.2, 1.35);
            p.line(1.8, -1.4, 1.8, 4.2, 1.35);
        }
        '\u{E718}' | '\u{E77A}' => {
            // PIN / UNPIN
            p.poly(&[(-3.4, -6.8), (3.4, -6.8), (2.4, -1.2), (5.0, 1.6), (-5.0, 1.6), (-2.4, -1.2)], true, false, 1.55);
            p.line(0.0, 1.8, 0.0, 7.4, 1.6);
            if glyph == '\u{E77A}' {
                p.line(-7.2, -7.0, 7.2, 7.0, 1.6);
            }
        }
        '\u{E711}' => {
            // CLOSE
            p.line(-5.4, -5.4, 5.4, 5.4, 1.8);
            p.line(5.4, -5.4, -5.4, 5.4, 1.8);
        }
        '\u{E73E}' => {
            // CHECK
            p.poly(&[(-6.0, 0.4), (-1.8, 4.8), (6.4, -4.6)], false, false, 1.9);
        }
        '\u{E76C}' => p.poly(&[(-2.6, -5.6), (3.2, 0.0), (-2.6, 5.6)], false, false, 1.85), // RIGHT
        '\u{E76B}' => p.poly(&[(2.6, -5.6), (-3.2, 0.0), (2.6, 5.6)], false, false, 1.85),  // LEFT
        '\u{E70D}' => p.poly(&[(-5.6, -2.4), (0.0, 3.4), (5.6, -2.4)], false, false, 1.85), // DOWN
        '\u{E70E}' => p.poly(&[(-5.6, 2.4), (0.0, -3.4), (5.6, 2.4)], false, false, 1.85),  // UP
        '\u{E72B}' => {
            // BACK
            p.line(-6.2, 0.0, 6.4, 0.0, 1.8);
            p.poly(&[(-1.6, -4.8), (-6.4, 0.0), (-1.6, 4.8)], false, false, 1.8);
        }
        '\u{E8B7}' => {
            // FOLDER
            p.poly(&[(-7.2, -5.6), (-1.8, -5.6), (0.2, -3.4), (7.2, -3.4), (7.2, 6.2), (-7.2, 6.2)], true, false, 1.6);
        }
        '\u{E8A5}' => {
            // FILE
            p.poly(&[(-5.4, -7.2), (2.0, -7.2), (5.6, -3.6), (5.6, 7.2), (-5.4, 7.2)], true, false, 1.55);
            p.poly(&[(1.8, -7.0), (1.8, -3.4), (5.4, -3.4)], false, false, 1.4);
        }
        '\u{E774}' => {
            // GLOBE
            p.circle(0.0, 0.0, 6.8, false, 1.55);
            p.line(-6.6, 0.0, 6.6, 0.0, 1.3);
            p.arc(-3.6, 0.0, 7.6, -0.95, 0.95, 1.25);
            p.arc(3.6, 0.0, 7.6, PI - 0.95, PI + 0.95, 1.25);
        }
        '\u{E8EF}' => {
            // CALC
            p.rrect(-5.8, -7.4, 11.6, 14.8, 2.0, false, 1.55);
            p.rrect(-3.6, -5.0, 7.2, 2.8, 0.8, true, 0.0);
            for (x, y) in [(-2.6, 0.8), (2.6, 0.8), (-2.6, 4.2), (2.6, 4.2)] {
                p.circle(x, y, 1.05, true, 0.0);
            }
        }
        '\u{E8C8}' => {
            // COPY
            p.rrect(-2.8, -3.2, 9.0, 10.2, 1.8, false, 1.55);
            p.poly(&[(-2.8, 3.8), (-6.2, 3.8), (-6.2, -6.8), (2.4, -6.8), (2.4, -3.2)], false, false, 1.5);
        }
        '\u{E77F}' => {
            // PASTE
            p.rrect(-5.8, -5.4, 11.6, 12.6, 2.0, false, 1.55);
            p.rrect(-2.8, -7.2, 5.6, 3.0, 1.0, true, 0.0);
        }
        '\u{E722}' => {
            // CAMERA
            p.rrect(-7.2, -4.4, 14.4, 10.4, 2.2, false, 1.55);
            p.poly(&[(-3.4, -4.4), (-2.0, -6.4), (2.0, -6.4), (3.4, -4.4)], false, false, 1.5);
            p.circle(0.0, 0.8, 2.8, false, 1.55);
        }
        '\u{E720}' => {
            // MIC
            p.rrect(-2.6, -7.4, 5.2, 8.8, 2.6, false, 1.6);
            p.arc(0.0, -1.2, 5.4, 0.1, PI - 0.1, 1.55);
            p.line(0.0, 4.2, 0.0, 7.4, 1.6);
        }
        '\u{E706}' => {
            // SUN
            p.circle(0.0, 0.0, 3.8, false, 1.65);
            for i in 0..8 {
                let a = i as f32 * PI * 0.25;
                p.line(5.8 * a.cos(), 5.8 * a.sin(), 7.9 * a.cos(), 7.9 * a.sin(), 1.55);
            }
        }
        '\u{E916}' => {
            // TIMER
            p.circle(0.0, 1.0, 6.2, false, 1.55);
            p.line(-2.2, -7.4, 2.2, -7.4, 1.6);
            p.line(0.0, -7.4, 0.0, -5.2, 1.5);
            p.line(0.0, 1.0, 2.6, -1.8, 1.6);
        }
        '\u{E823}' => {
            // CLOCK
            p.circle(0.0, 0.0, 6.8, false, 1.55);
            p.poly(&[(0.0, -4.0), (0.0, 0.2), (3.2, 2.0)], false, false, 1.6);
        }
        '\u{E950}' => {
            // CPU
            p.rrect(-5.0, -5.0, 10.0, 10.0, 1.8, false, 1.55);
            p.rrect(-2.2, -2.2, 4.4, 4.4, 0.8, true, 0.0);
            for t in [-2.4, 2.4] {
                p.line(t, -7.8, t, -5.0, 1.45);
                p.line(t, 5.0, t, 7.8, 1.45);
                p.line(-7.8, t, -5.0, t, 1.45);
                p.line(5.0, t, 7.8, t, 1.45);
            }
        }
        '\u{EEA0}' => {
            // MEMORY
            p.rrect(-7.6, -4.4, 15.2, 8.8, 1.8, false, 1.55);
            for x in [-4.2, 0.0, 4.2] {
                p.rrect(x - 1.2, -1.8, 2.4, 3.6, 0.6, true, 0.0);
                p.line(x, 4.4, x, 6.6, 1.4);
            }
        }
        '\u{EDA2}' => {
            // DISK
            p.rrect(-7.2, -4.8, 14.4, 9.6, 2.2, false, 1.55);
            p.line(-7.0, 0.8, 7.0, 0.8, 1.3);
            p.circle(4.0, 2.8, 1.1, true, 0.0);
        }
        '\u{E968}' => {
            // NETWORK
            p.line(-3.4, -6.6, -3.4, 6.2, 1.65);
            p.poly(&[(-6.4, -3.2), (-3.4, -6.6), (-0.4, -3.2)], false, false, 1.65);
            p.line(3.4, 6.6, 3.4, -6.2, 1.65);
            p.poly(&[(0.4, 3.2), (3.4, 6.6), (6.4, 3.2)], false, false, 1.65);
        }
        '\u{E7F6}' => {
            // HEADPHONES
            p.arc(0.0, 0.4, 6.4, PI, TAU, 1.65);
            p.rrect(-7.4, -0.2, 3.2, 6.2, 1.5, true, 0.0);
            p.rrect(4.2, -0.2, 3.2, 6.2, 1.5, true, 0.0);
        }
        '\u{E7F5}' => {
            // SPEAKER
            p.rrect(-5.4, -7.2, 10.8, 14.4, 2.2, false, 1.55);
            p.circle(0.0, 2.0, 2.8, false, 1.5);
            p.circle(0.0, -3.6, 1.1, true, 0.0);
        }
        '\u{E765}' => {
            // KEYBOARD
            p.rrect(-7.6, -4.8, 15.2, 9.6, 2.0, false, 1.55);
            p.line(-3.8, 1.8, 3.8, 1.8, 1.55);
            for x in [-4.2, -1.4, 1.4, 4.2] {
                p.circle(x, -1.4, 0.9, true, 0.0);
            }
        }
        '\u{E77B}' => {
            // PERSON
            p.circle(0.0, -3.4, 3.2, false, 1.6);
            p.arc(0.0, 7.6, 6.4, PI + 0.35, TAU - 0.35, 1.65);
        }
        '\u{E771}' => {
            // BRUSH
            p.line(-1.0, 0.6, 6.6, -7.0, 2.0);
            p.circle(-3.4, 3.4, 3.2, false, 1.6);
            p.line(-6.6, 6.2, -3.6, 6.2, 1.6);
        }
        '\u{E71D}' => {
            // APPS (2x2 grid)
            for (x, y) in [(-6.2, -6.2), (1.0, -6.2), (-6.2, 1.0), (1.0, 1.0)] {
                p.rrect(x, y, 5.2, 5.2, 1.5, false, 1.55);
            }
        }
        '\u{E946}' => {
            // INFO
            p.circle(0.0, 0.0, 6.8, false, 1.55);
            p.line(0.0, -0.8, 0.0, 3.8, 1.75);
            p.circle(0.0, -3.6, 1.05, true, 0.0);
        }
        '\u{E71B}' => {
            // LINK
            p.arc(-2.8, 0.0, 3.4, FRAC_PI_2, PI + FRAC_PI_2, 1.65);
            p.arc(2.8, 0.0, 3.4, -FRAC_PI_2, FRAC_PI_2, 1.65);
            p.line(-2.6, 0.0, 2.6, 0.0, 1.65);
        }
        '\u{EA18}' => {
            // SHIELD
            p.poly(&[(0.0, -7.4), (6.2, -4.8), (5.6, 1.6), (0.0, 7.4), (-5.6, 1.6), (-6.2, -4.8)], true, false, 1.6);
        }
        '\u{E8B9}' => {
            // PICTURE
            p.rrect(-7.0, -5.6, 14.0, 11.2, 2.0, false, 1.55);
            p.circle(-3.2, -1.8, 1.3, true, 0.0);
            p.poly(&[(-5.8, 4.6), (-0.8, -0.4), (2.4, 2.6), (4.4, 0.8), (6.2, 4.6)], false, false, 1.45);
        }
        '\u{E8D2}' => {
            // TEXT
            p.line(-5.4, -5.8, 5.4, -5.8, 1.8);
            p.line(0.0, -5.8, 0.0, 6.2, 1.8);
        }
        '\u{E712}' => {
            // MORE
            for x in [-5.2, 0.0, 5.2] {
                p.circle(x, 0.0, 1.35, true, 0.0);
            }
        }
        '\u{EC0A}' => {
            // LEAF
            p.poly(&[(-5.4, 5.4), (-4.4, -2.0), (1.2, -6.2), (6.4, -6.2), (5.4, 0.8), (0.8, 5.4)], true, false, 1.55);
            p.line(-5.6, 5.6, 2.4, -2.4, 1.45);
        }
        '\u{EC4A}' => {
            // SPEED
            p.arc(0.0, 2.2, 6.8, PI - 0.3, TAU + 0.3, 1.6);
            p.line(0.0, 2.2, 3.8, -2.4, 1.75);
            p.circle(0.0, 2.2, 1.3, true, 0.0);
        }
        '\u{E943}' => {
            // CODE
            p.poly(&[(-2.6, -4.8), (-7.2, 0.0), (-2.6, 4.8)], false, false, 1.7);
            p.poly(&[(2.6, -4.8), (7.2, 0.0), (2.6, 4.8)], false, false, 1.7);
        }
        '\u{E80F}' => {
            // HOME
            p.poly(&[(-7.2, -0.4), (0.0, -6.8), (7.2, -0.4)], false, false, 1.65);
            p.poly(&[(-5.0, -1.2), (-5.0, 6.4), (5.0, 6.4), (5.0, -1.2)], false, false, 1.6);
        }
        '\u{ED1A}' => {
            // HIDE
            p.arc(0.0, 2.6, 7.2, PI + 0.45, TAU - 0.45, 1.55);
            p.arc(0.0, -2.6, 7.2, 0.45, PI - 0.45, 1.55);
            p.line(-6.8, -6.2, 6.8, 6.2, 1.65);
        }
        '\u{E8A7}' => {
            // WINDOW
            p.rrect(-7.0, -5.8, 14.0, 11.6, 2.0, false, 1.55);
            p.line(-6.8, -1.8, 6.8, -1.8, 1.4);
        }
        '\u{F272}' => {
            // FOCUS
            p.circle(0.0, 0.0, 6.8, false, 1.5);
            p.circle(0.0, 0.0, 3.6, false, 1.4);
            p.circle(0.0, 0.0, 1.2, true, 0.0);
        }
        '\u{E9D5}' => {
            // TODO
            p.poly(&[(-6.8, -3.2), (-4.8, -1.0), (-2.0, -4.4)], false, false, 1.6);
            p.line(0.4, -2.8, 6.8, -2.8, 1.6);
            p.circle(-4.6, 3.4, 1.1, true, 0.0);
            p.line(0.4, 3.4, 6.8, 3.4, 1.6);
        }
        '\u{F0E3}' => {
            // STASH
            p.rrect(-6.8, -5.4, 13.6, 10.8, 2.0, false, 1.55);
            p.poly(&[(-6.6, 0.6), (-2.4, 0.6), (-1.4, 2.6), (1.4, 2.6), (2.4, 0.6), (6.6, 0.6)], false, false, 1.45);
        }
        '\u{E945}' => {
            // BOLT
            p.poly(&[(1.2, -7.4), (-4.6, 0.6), (0.4, 0.6), (-1.2, 7.4), (4.6, -0.6), (-0.4, -0.6)], true, false, 1.55);
        }
        '\u{E7F4}' => {
            // SCREEN
            p.rrect(-7.2, -6.2, 14.4, 9.6, 1.8, false, 1.55);
            p.line(0.0, 3.4, 0.0, 6.4, 1.6);
            p.line(-3.8, 6.4, 3.8, 6.4, 1.6);
        }
        '\u{E707}' => {
            // PLACE
            p.arc(0.0, -2.2, 4.8, PI - 0.5, TAU + 0.5, 1.6);
            p.poly(&[(-4.2, 0.2), (0.0, 7.0), (4.2, 0.2)], false, false, 1.6);
            p.circle(0.0, -2.2, 1.4, true, 0.0);
        }
        '\u{EC15}' => {
            // CAST
            p.poly(&[(-7.0, -2.6), (-7.0, -5.6), (7.0, -5.6), (7.0, 5.6), (1.2, 5.6)], false, false, 1.55);
            p.circle(-6.2, 5.0, 1.1, true, 0.0);
            p.arc(-6.8, 5.6, 3.6, -FRAC_PI_2, 0.0, 1.45);
            p.arc(-6.8, 5.6, 6.4, -FRAC_PI_2, 0.0, 1.45);
        }
        '\u{EF3C}' => {
            // PICKER
            p.line(-5.8, 5.8, 2.2, -2.2, 2.2);
            p.line(1.2, -4.4, 4.4, -1.2, 1.8);
            p.circle(4.6, -4.6, 2.2, true, 0.0);
        }
        '\u{E776}' => {
            // ACCESS
            p.circle(0.0, -5.2, 1.7, true, 0.0);
            p.line(-6.2, -1.8, 6.2, -1.8, 1.65);
            p.line(0.0, -1.8, 0.0, 2.2, 1.7);
            p.line(0.0, 2.2, -3.4, 7.0, 1.65);
            p.line(0.0, 2.2, 3.4, 7.0, 1.65);
        }
        '\u{E70F}' => {
            // EDIT
            p.poly(&[(-6.2, 6.2), (-5.2, 2.2), (3.4, -6.4), (6.4, -3.4), (-2.2, 5.2)], true, false, 1.55);
        }
        '\u{E8D7}' => {
            // KEY
            p.circle(-3.4, 0.0, 3.4, false, 1.6);
            p.line(0.0, 0.0, 7.2, 0.0, 1.65);
            p.line(4.4, 0.0, 4.4, 2.8, 1.6);
            p.line(6.8, 0.0, 6.8, 2.2, 1.6);
        }
        '\u{E71A}' => {
            // STOP
            p.rrect(-5.2, -5.2, 10.4, 10.4, 2.0, true, 0.0);
        }
        _ => {
            p.circle(0.0, 0.0, 4.2, false, 1.5);
        }
    }
}
