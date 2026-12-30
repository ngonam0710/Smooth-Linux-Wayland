//! Decoding and encoding PNG/JPEG/WebP/ICO/BMP and scalable SVG icons into premultiplied BGRA `Pixels`.
use crate::Result;
use std::path::Path;

#[derive(Clone, PartialEq)]
pub struct Pixels {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}

impl std::fmt::Debug for Pixels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}x{}", self.w, self.h)
    }
}

impl Pixels {
    pub fn rgba(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.bgra.len());
        for p in self.bgra.chunks_exact(4) {
            out.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
        out
    }

    pub fn from_unpremultiplied_rgba(w: u32, h: u32, rgba: &[u8]) -> Self {
        let mut bgra = Vec::with_capacity(rgba.len());
        for p in rgba.chunks_exact(4) {
            let a = p[3] as u32;
            let b = ((p[2] as u32 * a + 127) / 255) as u8;
            let g = ((p[1] as u32 * a + 127) / 255) as u8;
            let r = ((p[0] as u32 * a + 127) / 255) as u8;
            bgra.extend_from_slice(&[b, g, r, p[3]]);
        }
        Pixels { w, h, bgra }
    }

    pub fn shrink(&self, w: u32, h: u32) -> Pixels {
        let (w, h) = (w.clamp(1, self.w.max(1)), h.clamp(1, self.h.max(1)));
        if self.w == 0 || self.h == 0 {
            return Pixels { w: 1, h: 1, bgra: vec![0, 0, 0, 0] };
        }
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            let (y0, y1) = (y * self.h / h, ((y + 1) * self.h / h).max(y * self.h / h + 1));
            for x in 0..w {
                let (x0, x1) = (x * self.w / w, ((x + 1) * self.w / w).max(x * self.w / w + 1));
                let mut s = [0u32; 4];
                for yy in y0..y1 {
                    let start = ((yy * self.w + x0) * 4) as usize;
                    let end = ((yy * self.w + x1) * 4) as usize;
                    for p in self.bgra[start..end].chunks_exact(4) {
                        for i in 0..4 {
                            s[i] += p[i] as u32;
                        }
                    }
                }
                let n = ((y1 - y0) * (x1 - x0)).max(1);
                out.extend(s.map(|v| (v / n) as u8));
            }
        }
        Pixels { w, h, bgra: out }
    }

    pub fn blur(&mut self, radius: usize) {
        let (w, h) = (self.w as usize, self.h as usize);
        if w == 0 || h == 0 || radius == 0 {
            return;
        }
        let mut tmp = vec![0u8; self.bgra.len()];
        let pass = |src: &[u8], dst: &mut [u8], n: usize, lines: usize, step: usize, line: usize| {
            for l in 0..lines {
                let at = |i: isize| l * line + (i.clamp(0, n as isize - 1) as usize) * step;
                for c in 0..4 {
                    let r = radius as isize;
                    let mut sum: u32 = (-r..=r).map(|i| src[at(i) + c] as u32).sum();
                    for i in 0..n as isize {
                        dst[at(i) + c] = (sum / (2 * r as u32 + 1)) as u8;
                        sum = sum + src[at(i + r + 1) + c] as u32 - src[at(i - r) + c] as u32;
                    }
                }
            }
        };
        for _ in 0..3 {
            pass(&self.bgra, &mut tmp, w, h, 4, w * 4);
            pass(&tmp, &mut self.bgra, h, w, w * 4, 4);
        }
    }
}

pub fn load(path: &str, max: u32) -> Result<Pixels> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let lower = path.to_lowercase();
    if lower.ends_with(".svg") || lower.ends_with(".svgz") || bytes.starts_with(b"<svg") || bytes.starts_with(b"<?xml") {
        if let Ok(px) = decode_svg(&bytes, if max == 0 { 128 } else { max }) {
            return Ok(px);
        }
    }
    decode(&bytes, max)
}

pub fn decode_svg(bytes: &[u8], target: u32) -> Result<Pixels> {
    let opt = usvg::Options::default();
    let tree = usvg::Tree::from_data(bytes, &opt).map_err(|e| e.to_string())?;
    let sz = tree.size();
    let max_side = target.max(16) as f32;
    let k = max_side / sz.width().max(sz.height()).max(1.0);
    let pw = ((sz.width() * k).round() as u32).max(1);
    let ph = ((sz.height() * k).round() as u32).max(1);
    let mut pm = tiny_skia::Pixmap::new(pw, ph).ok_or_else(|| "svg pixmap alloc failed".to_string())?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(k, k), &mut pm.as_mut());
    // `tiny-skia` already stores premultiplied RGBA; swap R and B into premultiplied BGRA.
    let mut bgra = Vec::with_capacity(pm.data().len());
    for p in pm.data().chunks_exact(4) {
        bgra.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
    }
    Ok(Pixels { w: pw, h: ph, bgra })
}

pub fn decode(bytes: &[u8], max: u32) -> Result<Pixels> {
    if bytes.starts_with(b"<svg") || bytes.starts_with(b"<?xml") {
        if let Ok(px) = decode_svg(bytes, if max == 0 { 128 } else { max }) {
            return Ok(px);
        }
    }
    let mut img = ::image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return Err("empty image".into());
    }
    if max > 0 && w.max(h) > max {
        img = img.resize(max, max, ::image::imageops::FilterType::Triangle);
    }
    let rgba = img.to_rgba8();
    Ok(Pixels::from_unpremultiplied_rgba(rgba.width(), rgba.height(), rgba.as_raw()))
}

pub fn save_png(path: &Path, p: &Pixels) -> Result<()> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut rgba = Vec::with_capacity(p.bgra.len());
    for px in p.bgra.chunks_exact(4) {
        let a = px[3];
        if a == 0 {
            rgba.extend_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
        } else {
            let af = a as f32 / 255.0;
            let r = (px[2] as f32 / af).round().clamp(0.0, 255.0) as u8;
            let g = (px[1] as f32 / af).round().clamp(0.0, 255.0) as u8;
            let b = (px[0] as f32 / af).round().clamp(0.0, 255.0) as u8;
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    let buf: ::image::ImageBuffer<::image::Rgba<u8>, Vec<u8>> =
        ::image::ImageBuffer::from_raw(p.w, p.h, rgba).ok_or_else(|| "invalid buffer size".to_string())?;
    buf.save_with_format(path, ::image::ImageFormat::Png).map_err(|e| e.to_string())
}

pub fn trim(p: Pixels) -> Pixels {
    if p.w <= 4 || p.h <= 4 {
        return p;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (p.w, p.h, 0u32, 0u32);
    for y in 0..p.h {
        for x in 0..p.w {
            if p.bgra[((y * p.w + x) * 4 + 3) as usize] > 8 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    if x0 >= x1 || y0 >= y1 || (x0 == 0 && y0 == 0 && x1 == p.w && y1 == p.h) {
        return p;
    }
    let (nw, nh) = (x1 - x0, y1 - y0);
    let mut out = Vec::with_capacity((nw * nh * 4) as usize);
    for y in y0..y1 {
        let s = ((y * p.w + x0) * 4) as usize;
        let e = ((y * p.w + x1) * 4) as usize;
        out.extend_from_slice(&p.bgra[s..e]);
    }
    Pixels { w: nw, h: nh, bgra: out }
}
