//! Per-monitor overlay manager: island row, expanding pill/panels, popovers, sheets, menus, tooltips, and input regions.
use crate::layout;
use crate::state::*;
use crate::surface::{px, Cx, Place, Poke, Surface};
use crate::ui::{Ctx, Spot};
use crate::views;
use smooth_compose::glass::{Backdrop, GlassStyle};
use smooth_compose::parts::Lens;
use smooth_compose::play::{Away, Carrier};
use smooth_compose::{Bitmap, Gfx};
use smooth_core::config::{Edge, Glass as GlassCfg, Hide, Island};
use smooth_core::{rect, Rect};
use smooth_motion::Motion;
use smooth_platform::util::Monitor;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tiny_skia::PixmapMut;

#[derive(Clone, Debug, PartialEq)]
pub struct Panel {
    pub what: What,
    pub monitor: isize,
    pub from: Rect,
}

#[derive(Default, Clone)]
pub struct Shown {
    pub panel: Option<Panel>,
    pub menu: Option<Panel>,
    pub tip: Option<Panel>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Menu,
    Sheet,
    Pop,
    Bar(Island),
}

pub fn grows_from(st: &State, w: &What) -> Option<Island> {
    if st.cfg.bar.floating_panels {
        None
    } else {
        panel_owner(w)
    }
}

pub fn panel_owner(w: &What) -> Option<Island> {
    match w {
        What::Home | What::Start | What::Code | What::Clips | What::Shot | What::Update => Some(Island::Pill),
        What::Quick(_) => Some(Island::Status),
        _ => None,
    }
}

pub fn in_the_middle(w: &What) -> bool {
    matches!(w, What::Settings(_) | What::Welcome(_) | What::Switcher)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Here,
    Pill,
    Panel,
    Gone,
}

impl Side {
    pub fn shows(self, i: Island) -> bool {
        match self {
            Side::Here => true,
            Side::Pill => i == Island::Pill,
            Side::Panel | Side::Gone => false,
        }
    }
}

pub struct Overlay {
    pub m: Monitor,
    pub scale: f32,
    pub ctx: Ctx,
    gfx: Rc<Gfx>,
    pub style: GlassStyle,
    pub wall_blur: Option<Rc<Bitmap>>,
    pub lens: Lens,
    pub bar: Vec<(Island, Surface, Carrier)>,
    pub pop: Option<Surface>,
    pub sheet: Option<Surface>,
    pub menu: Option<Surface>,
    pub tip: Option<Surface>,
    leaving: Vec<Surface>,
    pub side: Side,
    pub revealed: bool,
    pub pointer: Option<(f32, f32)>, // logical monitor coords
}

impl Overlay {
    pub fn new(gfx: &Rc<Gfx>, st: &State, m: Monitor, wall_blur: Option<Rc<Bitmap>>) -> Self {
        let scale = (m.scale * st.cfg.general.size.factor()).clamp(0.75, 4.0);
        let ctx = Ctx {
            apps: 0,
            monitor: m.id,
            w: m.w as f32 / scale,
            h: m.h as f32 / scale,
        };
        let style = Self::make_style(st, scale, wall_blur.clone());
        Self {
            m,
            scale,
            ctx,
            gfx: gfx.clone(),
            style,
            wall_blur,
            lens: Lens::new(),
            bar: Vec::new(),
            pop: None,
            sheet: None,
            menu: None,
            tip: None,
            leaving: Vec::new(),
            side: Side::Here,
            revealed: false,
            pointer: None,
        }
    }

    fn make_style(st: &State, scale: f32, wall_blur: Option<Rc<Bitmap>>) -> GlassStyle {
        let backdrop = if !st.look.transparency {
            Backdrop::Solid
        } else {
            match st.cfg.look.glass {
                GlassCfg::Live => Backdrop::Live(wall_blur),
                GlassCfg::Wallpaper => match wall_blur {
                    Some(b) => Backdrop::Wallpaper(b),
                    None => Backdrop::Solid,
                },
                GlassCfg::Solid => Backdrop::Solid,
            }
        };
        let strength = if st.pal.dark { 1.0 } else { 0.55 };
        GlassStyle::new(backdrop, scale, strength)
    }

    pub fn set_wallpaper(&mut self, st: &State, wall_blur: Option<Rc<Bitmap>>) {
        self.wall_blur = wall_blur;
        self.style = Self::make_style(st, self.scale, self.wall_blur.clone());
    }

    pub fn island_rect(&self, island: Island) -> Option<Rect> {
        self.bar.iter().find(|(i, _, _)| *i == island).map(|(_, s, _)| s.logical_rect)
    }

    pub fn sync(&mut self, st: &State, shown: &Shown, dirty: u32, motion: Motion) {
        let new_scale = (self.m.scale * st.cfg.general.size.factor()).clamp(0.75, 4.0);
        if (new_scale - self.scale).abs() > 0.01 {
            self.scale = new_scale;
            self.ctx.w = self.m.w as f32 / self.scale;
            self.ctx.h = self.m.h as f32 / self.scale;
        }
        self.style = Self::make_style(st, self.scale, self.wall_blur.clone());

        // Determine auto-hide state
        let has_panel_here = shown.panel.as_ref().is_some_and(|p| p.monitor == self.m.id);
        let has_middle = shown.panel.as_ref().is_some_and(|p| p.monitor == self.m.id && in_the_middle(&p.what));
        let fullscreen_here = st.cfg.games.step_aside
            && st.active != 0
            && smooth_platform::wins::fullscreen(st.active) == Some(self.m.id);
        let away = fullscreen_here || st.cfg.bar.hide == Hide::Always;
        let news = !matches!(st.pill(), Pill::Idle | Pill::Media);
        let next_side = if !away || self.revealed || (has_panel_here && !has_middle) {
            Side::Here
        } else if news && !fullscreen_here {
            Side::Pill
        } else if has_middle {
            Side::Panel
        } else {
            Side::Gone
        };

        // Check if a panel grows directly out of an island (Pill or Status)
        let grown_panel = shown
            .panel
            .as_ref()
            .filter(|p| p.monitor == self.m.id)
            .and_then(|p| Some((grows_from(st, &p.what)?, &p.what)));
        let grown_size = grown_panel.map(|(isl, what)| (isl, views::size(st, &self.gfx.shared, self.ctx, what)));

        let placed = layout::islands(st, &self.gfx.shared, &mut self.ctx, grown_size);
        let bottom = st.cfg.bar.edge == Edge::Bottom;
        let anchor = (0.5, if bottom { 1.0 } else { 0.0 });
        let gfx = self.gfx.clone();
        let ctx_val = self.ctx;
        let scale_val = self.scale;

        // Remove islands no longer in `placed`
        let mut old_bar = std::mem::take(&mut self.bar);
        let mut new_bar = Vec::with_capacity(placed.len());
        let away_vec = Away {
            x: 0.0,
            y: (if bottom { 64.0 } else { -64.0 }) * scale_val,
            scale: 0.88,
        };

        {
            let cx = Cx {
                gfx: &gfx,
                st,
                motion,
                ctx: ctx_val,
                scale: scale_val,
                lens: &self.lens,
            };
            for (isl, r) in &placed {
                let what_for_slot = match grown_panel {
                    Some((g_isl, g_what)) if g_isl == *isl => g_what.clone(),
                    _ => What::Island(*isl),
                };
                let visible_slot = next_side.shows(*isl);
                if let Some(pos) = old_bar.iter().position(|(i, _, _)| i == isl) {
                    let (_, mut surf, carrier) = old_bar.swap_remove(pos);
                    let was_shown = self.side.shows(*isl);
                    let sp = if was_shown && visible_slot { motion.panel() } else { None };
                    surf.place(&cx, what_for_slot, *r, anchor, sp, dirty);
                    if visible_slot && !was_shown {
                        carrier.enter(away_vec, motion.emerge(0.7));
                    } else if !visible_slot && was_shown {
                        carrier.leave(away_vec, motion.sink());
                    }
                    new_bar.push((*isl, surf, carrier));
                } else {
                    let surf = Surface::new(&cx, what_for_slot, *r, anchor, Duration::ZERO);
                    let carrier = Carrier::new();
                    if !visible_slot {
                        carrier.stow(away_vec);
                    }
                    new_bar.push((*isl, surf, carrier));
                }
            }
        }
        for (_, dead, _) in old_bar {
            dead.glass.hide(motion.content_out());
            self.leaving.push(dead);
        }
        self.bar = new_bar;
        self.side = next_side;

        // Floating popover (`pop`) or centered `sheet`
        let floating = shown
            .panel
            .as_ref()
            .filter(|p| p.monitor == self.m.id && grows_from(st, &p.what).is_none());

        match floating {
            Some(p) if in_the_middle(&p.what) => {
                Self::retire_slot(&mut self.pop, &mut self.leaving, motion);
                let sz = views::size(st, &gfx.shared, ctx_val, &p.what);
                let r = layout::middle(ctx_val, sz);
                let cx = Cx { gfx: &gfx, st, motion, ctx: ctx_val, scale: scale_val, lens: &self.lens };
                Self::sync_slot(&mut self.sheet, &cx, p.what.clone(), r, (0.5, 0.5), dirty, motion);
            }
            Some(p) => {
                Self::retire_slot(&mut self.sheet, &mut self.leaving, motion);
                let sz = views::size(st, &gfx.shared, ctx_val, &p.what);
                let from = if p.from.w > 0.0 {
                    p.from
                } else {
                    panel_owner(&p.what)
                        .and_then(|isl| self.island_rect(isl))
                        .unwrap_or_else(|| rect(ctx_val.w * 0.5 - 40.0, ctx_val.h - 54.0, 80.0, 46.0))
                };
                let r = layout::popover(st, ctx_val, from, sz);
                let cx = Cx { gfx: &gfx, st, motion, ctx: ctx_val, scale: scale_val, lens: &self.lens };
                Self::sync_slot(&mut self.pop, &cx, p.what.clone(), r, anchor, dirty, motion);
            }
            None => {
                Self::retire_slot(&mut self.pop, &mut self.leaving, motion);
                Self::retire_slot(&mut self.sheet, &mut self.leaving, motion);
            }
        }

        // Context menu (`menu`)
        match shown.menu.as_ref().filter(|m| m.monitor == self.m.id) {
            Some(m) => {
                let sz = views::size(st, &gfx.shared, ctx_val, &m.what);
                let r = layout::at(st, ctx_val, m.from.x, m.from.y, sz);
                let cx = Cx { gfx: &gfx, st, motion, ctx: ctx_val, scale: scale_val, lens: &self.lens };
                Self::sync_slot(&mut self.menu, &cx, m.what.clone(), r, (0.0, 0.0), dirty, motion);
            }
            None => Self::retire_slot(&mut self.menu, &mut self.leaving, motion),
        }

        // Hover tooltip (`tip`)
        match shown.tip.as_ref().filter(|t| t.monitor == self.m.id) {
            Some(t) => {
                let sz = views::size(st, &gfx.shared, ctx_val, &t.what);
                let r = layout::above(st, ctx_val, t.from, sz, 8.0);
                let cx = Cx { gfx: &gfx, st, motion, ctx: ctx_val, scale: scale_val, lens: &self.lens };
                Self::sync_slot(&mut self.tip, &cx, t.what.clone(), r, anchor, dirty, motion);
            }
            None => Self::retire_slot(&mut self.tip, &mut self.leaving, motion),
        }
    }

    fn sync_slot(
        slot: &mut Option<Surface>,
        cx: &Cx,
        what: What,
        r: Rect,
        anchor: (f32, f32),
        dirty: u32,
        motion: Motion,
    ) {
        match slot {
            Some(surf) => surf.place(cx, what, r, anchor, motion.panel(), dirty),
            None => *slot = Some(Surface::new(cx, what, r, anchor, motion.popover())),
        }
    }

    fn retire_slot(slot: &mut Option<Surface>, leaving: &mut Vec<Surface>, motion: Motion) {
        if let Some(s) = slot.take() {
            s.glass.hide(motion.content_out());
            leaving.push(s);
        }
    }

    /// Hit-test from top layer (`Menu` -> `Sheet` -> `Pop` -> `Bar(Island)`).
    pub fn hit(&self, lx: f32, ly: f32) -> Option<(Slot, Place, Spot, Rect)> {
        if let Some(m) = &self.menu {
            if let Some((pl, sp, r)) = m.hit(lx, ly) {
                return Some((Slot::Menu, pl, sp, r));
            }
        }
        if let Some(s) = &self.sheet {
            if let Some((pl, sp, r)) = s.hit(lx, ly) {
                return Some((Slot::Sheet, pl, sp, r));
            }
        }
        if let Some(p) = &self.pop {
            if let Some((pl, sp, r)) = p.hit(lx, ly) {
                return Some((Slot::Pop, pl, sp, r));
            }
        }
        for (isl, surf, _) in self.bar.iter().rev() {
            if self.side.shows(*isl) {
                if let Some((pl, sp, r)) = surf.hit(lx, ly) {
                    return Some((Slot::Bar(*isl), pl, sp, r));
                }
            }
        }
        None
    }

    pub fn contains_surface(&self, lx: f32, ly: f32) -> Option<Slot> {
        if self.menu.as_ref().is_some_and(|s| s.logical_rect.contains(lx, ly)) {
            return Some(Slot::Menu);
        }
        if self.sheet.as_ref().is_some_and(|s| s.logical_rect.contains(lx, ly)) {
            return Some(Slot::Sheet);
        }
        if self.pop.as_ref().is_some_and(|s| s.logical_rect.contains(lx, ly)) {
            return Some(Slot::Pop);
        }
        for (isl, s, _) in &self.bar {
            if self.side.shows(*isl) && s.logical_rect.contains(lx, ly) {
                return Some(Slot::Bar(*isl));
            }
        }
        None
    }

    pub fn surface_mut(&mut self, slot: Slot) -> Option<&mut Surface> {
        match slot {
            Slot::Menu => self.menu.as_mut(),
            Slot::Sheet => self.sheet.as_mut(),
            Slot::Pop => self.pop.as_mut(),
            Slot::Bar(i) => self.bar.iter_mut().find(|(isl, _, _)| *isl == i).map(|(_, s, _)| s),
        }
    }

    pub fn poke_app(&mut self, id: &str, p: Poke, motion: Motion) {
        let key = format!("app:{id}");
        for (isl, surf, _) in &mut self.bar {
            if *isl == Island::Apps {
                surf.poke(&key, p, motion);
            }
        }
    }

    pub fn update_pointer(&mut self, st: &State, lx: f32, ly: f32, motion: Motion) -> (Option<(String, Rect)>, bool) {
        let prev_ptr = self.pointer;
        self.pointer = Some((lx, ly));
        self.lens.follow(lx);
        let over_apps = self
            .bar
            .iter()
            .find(|(i, _, _)| *i == Island::Apps)
            .is_some_and(|(_, s, _)| self.side.shows(Island::Apps) && s.logical_rect.inset(-12.0, -16.0).contains(lx, ly));
        let lens_on = over_apps && st.cfg.bar.magnify;
        self.lens.set_active(lens_on, motion.follow());
        let mut changed = lens_on && prev_ptr.is_none_or(|(px, _)| (px - lx).abs() > 0.25);

        // Auto-hide reveal check
        let bottom = st.cfg.bar.edge == Edge::Bottom;
        let near_edge = if bottom { ly >= self.ctx.h - 4.0 } else { ly <= 4.0 };
        let far_away = if bottom { ly < self.ctx.h - 90.0 } else { ly > 90.0 };
        let was_revealed = self.revealed;
        if near_edge {
            self.revealed = true;
        } else if far_away && self.pop.is_none() && self.menu.is_none() {
            self.revealed = false;
        }
        if self.revealed != was_revealed {
            changed = true;
        }

        // Clear hover on lower layers and update top hit layer
        let top_slot = self.contains_surface(lx, ly);
        if top_slot != Some(Slot::Menu) {
            if let Some(s) = &mut self.menu {
                changed |= s.clear_hover();
            }
        }
        if top_slot != Some(Slot::Sheet) {
            if let Some(s) = &mut self.sheet {
                changed |= s.clear_hover();
            }
        }
        if top_slot != Some(Slot::Pop) {
            if let Some(s) = &mut self.pop {
                changed |= s.clear_hover();
            }
        }
        for (isl, s, _) in &mut self.bar {
            if top_slot != Some(Slot::Bar(*isl)) {
                changed |= s.clear_hover();
            }
        }

        if let Some(slot) = top_slot {
            let hit_rect = self.hit(lx, ly).map(|(_, _, _, r)| r);
            if let Some(surf) = self.surface_mut(slot) {
                let (tip_opt, hover_changed) = surf.update_hover(lx, ly, motion);
                changed |= hover_changed;
                if let Some(tip) = tip_opt {
                    return (Some((tip, hit_rect.unwrap_or(rect(lx, ly, 1.0, 1.0)))), changed);
                }
            }
        }
        (None, changed)
    }

    pub fn leave_pointer(&mut self, motion: Motion) {
        self.pointer = None;
        self.revealed = false;
        self.lens.set_active(false, motion.follow());
        for (_, s, _) in &mut self.bar {
            let _ = s.clear_hover();
        }
        for s in [&mut self.pop, &mut self.sheet, &mut self.menu] {
            if let Some(s) = s {
                let _ = s.clear_hover();
            }
        }
    }

    /// Union of all currently visible surfaces' physical bounding boxes, clamped to monitor dimensions.
    pub fn paint_bounds(&self, now: Instant) -> Option<(i32, i32, i32, i32)> {
        let mut acc: Option<(i32, i32, i32, i32)> = None;
        let mut add = |b: Option<(i32, i32, i32, i32)>| {
            if let Some((x0, y0, x1, y1)) = b {
                acc = Some(match acc {
                    Some((ax0, ay0, ax1, ay1)) => (ax0.min(x0), ay0.min(y0), ax1.max(x1), ay1.max(y1)),
                    None => (x0, y0, x1, y1),
                });
            }
        };

        for s in &self.leaving {
            add(s.paint_bounds(self.scale, (0.0, 0.0, 1.0), now));
        }
        for (_, surf, carrier) in &self.bar {
            let (ox, oy, csc, _) = carrier.sample(now);
            add(surf.paint_bounds(self.scale, (ox, oy, csc), now));
        }
        for slot in [&self.pop, &self.sheet, &self.menu, &self.tip] {
            if let Some(s) = slot {
                add(s.paint_bounds(self.scale, (0.0, 0.0, 1.0), now));
            }
        }
        acc.and_then(|(x0, y0, x1, y1)| {
            let cx0 = x0.clamp(0, self.m.w);
            let cy0 = y0.clamp(0, self.m.h);
            let cx1 = x1.clamp(0, self.m.w);
            let cy1 = y1.clamp(0, self.m.h);
            (cx0 < cx1 && cy0 < cy1).then_some((cx0, cy0, cx1, cy1))
        })
    }

    /// Physical `(x, y, w, h)` input rectangles on this output for `wl_surface.set_input_region`.
    /// When a panel or menu is open, clicking anywhere outside dismisses it, so we capture the whole screen;
    /// at rest, ONLY the glass islands (and 2px reveal edge when auto-hidden) accept pointer events!
    pub fn input_regions(&self, st: &State, modal_open: bool, now: Instant) -> Vec<(i32, i32, i32, i32)> {
        if modal_open || self.menu.is_some() || self.pop.is_some() || self.sheet.is_some() {
            return vec![(0, 0, self.m.w, self.m.h)];
        }
        let mut rects = Vec::new();
        for (isl, surf, carrier) in &self.bar {
            if !self.side.shows(*isl) {
                continue;
            }
            let (shape, op, _) = surf.glass.sample(now);
            if op <= 0.05 {
                continue;
            }
            let (cox, coy, _) = {
                let (x, y, sc, _) = carrier.sample(now);
                (x, y, sc)
            };
            let pad = 6.0 * self.scale;
            let r = rect(
                shape.rect.x + cox - pad,
                shape.rect.y + coy - pad,
                shape.rect.w + pad * 2.0,
                shape.rect.h + pad * 2.0,
            );
            rects.push((
                r.x.floor() as i32,
                r.y.floor() as i32,
                r.w.ceil().max(1.0) as i32,
                r.h.ceil().max(1.0) as i32,
            ));
        }

        // 2px reveal edge strip when bar is auto-hidden (unless a fullscreen game owns the edge)
        let fullscreen_here = st.cfg.games.step_aside
            && st.active != 0
            && smooth_platform::wins::fullscreen(st.active) == Some(self.m.id);
        if matches!(self.side, Side::Gone | Side::Pill) && !fullscreen_here {
            let strip_h = (3.0 * self.scale).ceil() as i32;
            if st.cfg.bar.edge == Edge::Bottom {
                rects.push((0, (self.m.h - strip_h).max(0), self.m.w, strip_h));
            } else {
                rects.push((0, 0, self.m.w, strip_h));
            }
        }
        rects
    }

    /// Composite all islands, fading panels, popovers, sheets, menus, and tooltips onto `target`.
    pub fn render(&mut self, target: &mut PixmapMut, st: &State, motion: Motion, now: Instant) -> bool {
        let mut animating = false;
        let cx = Cx {
            gfx: &self.gfx,
            st,
            motion,
            ctx: self.ctx,
            scale: self.scale,
            lens: &self.lens,
        };
        let style = self.style.clone();

        // Fading-out surfaces
        self.leaving.retain_mut(|s| {
            let m = s.composite(target, &cx, &style, (0.0, 0.0, 1.0), now);
            if m {
                animating = true;
            }
            s.glass.visible()
        });

        // Bar islands
        for (isl, surf, carrier) in &mut self.bar {
            if *isl == Island::Pill {
                surf.wave.set(&st.levels, now);
            }
            let (ox, oy, csc, cmoving) = carrier.sample(now);
            if cmoving {
                animating = true;
            }
            if surf.composite(target, &cx, &style, (ox, oy, csc), now) {
                animating = true;
            }
        }

        // Popover, Sheet, Menu, Tooltip
        for slot in [&mut self.pop, &mut self.sheet, &mut self.menu, &mut self.tip] {
            if let Some(s) = slot {
                if s.composite(target, &cx, &style, (0.0, 0.0, 1.0), now) {
                    animating = true;
                }
            }
        }

        let _ = px(Rect::default(), 1.0);
        animating
    }
}
