//! Graphics context and cached offscreen `Pixmap` layers.
use crate::painter::{Painter, Shared};
use std::cell::RefCell;
use std::rc::Rc;
use tiny_skia::Pixmap;

pub type Result<T> = std::result::Result<T, String>;

pub struct Gfx {
    pub shared: Shared,
}

impl Gfx {
    pub fn new() -> Result<Rc<Gfx>> {
        Ok(Rc::new(Gfx { shared: Shared::new()? }))
    }

    pub fn fonts() -> Result<Shared> {
        Shared::new()
    }

    pub fn layer(self: &Rc<Self>) -> Result<Layer> {
        Ok(Layer {
            gfx: self.clone(),
            pixmap: RefCell::new(None),
            logical_size: RefCell::new((0.0, 0.0)),
            scale: RefCell::new(1.0),
        })
    }

    /// Paint an offscreen buffer of physical size `w x h` at `scale`, returning premultiplied BGRA bytes.
    pub fn offscreen(&self, w: u32, h: u32, scale: f32, draw: impl FnOnce(&mut Painter)) -> Result<Vec<u8>> {
        let pw = w.max(1);
        let ph = h.max(1);
        let pm = RefCell::new(Pixmap::new(pw, ph).ok_or_else(|| "failed to allocate pixmap".to_string())?);
        {
            let mut p = Painter::new(&pm, &self.shared, (0.0, 0.0), scale, (pw as f32 / scale, ph as f32 / scale));
            draw(&mut p);
        }
        let pm = pm.into_inner();
        Ok(rgba_to_bgra(pm.data()))
    }
}

/// Cached painted layer in premultiplied RGBA (`tiny_skia::Pixmap`).
pub struct Layer {
    gfx: Rc<Gfx>,
    pub pixmap: RefCell<Option<Pixmap>>,
    pub logical_size: RefCell<(f32, f32)>,
    pub scale: RefCell<f32>,
}

impl Layer {
    pub fn paint(&self, w: f32, h: f32, scale: f32, draw: impl FnOnce(&mut Painter)) -> Result<()> {
        let pw = (w * scale).ceil().max(1.0) as u32;
        let ph = (h * scale).ceil().max(1.0) as u32;
        let mut slot = self.pixmap.borrow_mut();
        let reuse = slot.as_ref().is_some_and(|p| p.width() == pw && p.height() == ph);
        let pm = if reuse {
            let mut existing = slot.take().unwrap();
            existing.fill(tiny_skia::Color::TRANSPARENT);
            existing
        } else {
            Pixmap::new(pw, ph).ok_or_else(|| "failed to allocate layer pixmap".to_string())?
        };
        let cell = RefCell::new(pm);
        {
            let mut p = Painter::new(&cell, &self.gfx.shared, (0.0, 0.0), scale, (w, h));
            draw(&mut p);
        }
        *slot = Some(cell.into_inner());
        *self.logical_size.borrow_mut() = (w, h);
        *self.scale.borrow_mut() = scale;
        Ok(())
    }
}

pub fn rgba_to_bgra(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for px in rgba.chunks_exact(4) {
        out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
    }
    out
}

pub fn bgra_to_rgba(bgra: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bgra.len());
    for px in bgra.chunks_exact(4) {
        out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
    }
    out
}
