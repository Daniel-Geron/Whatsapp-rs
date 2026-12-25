//! A tiny CPU rasterizer for egui meshes.
//!
//! egui already anti-aliases by "feathering" (thin translucent triangles along edges), so a
//! plain point-sampled triangle filler with premultiplied-alpha blending gives the same result
//! as the GPU renderer. Rendering on the CPU means no OpenGL/DirectX driver is ever loaded,
//! which is where most of the memory of a typical GPU-backed UI goes.
//!
//! Pictures are scaled, so they get what a GPU does: bilinear filtering, from half-size copies
//! (mipmaps) when shrunk. Text isn't: its glyphs are drawn pixel for pixel.

use egui::epaint::{ClippedPrimitive, ImageDelta, Mesh, Primitive, Vertex};
use egui::{ImageData, TextureId};
use std::collections::HashMap;
use std::sync::OnceLock;

pub struct Texture {
    w: usize,
    h: usize,
    /// premultiplied sRGBA
    px: Vec<[u8; 4]>,
    /// Scale smoothly (pictures), or take the nearest pixel (text, QR codes).
    smooth: bool,
    /// The texture at half the size, made when it's first drawn that small.
    half: OnceLock<Option<Box<Texture>>>,
}

#[derive(Default)]
pub struct Textures {
    map: HashMap<TextureId, Texture>,
}

impl Textures {
    pub fn set(&mut self, id: TextureId, delta: &ImageDelta) {
        let ImageData::Color(img) = &delta.image;
        let [w, h] = img.resolution();
        let src = img.pixels().iter().map(|c| c.to_array());
        match delta.pos {
            None => {
                // (texture 0 is the font atlas)
                let smooth = id != TextureId::default() && delta.options.magnification == egui::TextureFilter::Linear;
                self.map.insert(id, Texture { w, h, px: src.collect(), smooth, half: OnceLock::new() });
            }
            Some([x0, y0]) => {
                let Some(t) = self.map.get_mut(&id) else { return };
                t.half = OnceLock::new();
                let src: Vec<[u8; 4]> = src.collect();
                for y in 0..h {
                    let dy = y0 + y;
                    if dy >= t.h {
                        break;
                    }
                    let n = w.min(t.w.saturating_sub(x0));
                    let d = dy * t.w + x0;
                    t.px[d..d + n].copy_from_slice(&src[y * w..y * w + n]);
                }
            }
        }
    }

    pub fn free(&mut self, id: TextureId) {
        self.map.remove(&id);
    }
}

pub struct Target<'a> {
    pub buf: &'a mut [u32],
    pub w: usize,
    pub h: usize,
}

#[inline(always)]
fn mul(a: u8, b: u8) -> u8 {
    ((a as u32 * b as u32 + 127) / 255) as u8
}

#[inline(always)]
fn blend(dst: u32, s: [u8; 4]) -> u32 {
    let a = s[3] as u32;
    if a == 255 {
        return (s[0] as u32) << 16 | (s[1] as u32) << 8 | s[2] as u32;
    }
    if a == 0 && s[0] == 0 && s[1] == 0 && s[2] == 0 {
        return dst;
    }
    let inv = 255 - a;
    let dr = (dst >> 16) & 0xff;
    let dg = (dst >> 8) & 0xff;
    let db = dst & 0xff;
    let r = (s[0] as u32 + (dr * inv + 127) / 255).min(255);
    let g = (s[1] as u32 + (dg * inv + 127) / 255).min(255);
    let b = (s[2] as u32 + (db * inv + 127) / 255).min(255);
    r << 16 | g << 8 | b
}

impl Texture {
    #[inline(always)]
    fn sample(&self, u: f32, v: f32) -> [u8; 4] {
        let x = ((u * self.w as f32) as isize).clamp(0, self.w as isize - 1) as usize;
        let y = ((v * self.h as f32) as isize).clamp(0, self.h as isize - 1) as usize;
        self.px[y * self.w + x]
    }

    /// Blends the four pixels around a point.
    #[inline(always)]
    fn sample_smooth(&self, u: f32, v: f32) -> [u8; 4] {
        // in 1/256ths of a pixel
        let x = ((u * self.w as f32 - 0.5) * 256.0).clamp(0.0, (self.w - 1) as f32 * 256.0) as usize;
        let y = ((v * self.h as f32 - 0.5) * 256.0).clamp(0.0, (self.h - 1) as f32 * 256.0) as usize;
        let (x0, y0, fx, fy) = (x >> 8, y >> 8, (x & 255) as u32, (y & 255) as u32);
        let x1 = (x0 + 1).min(self.w - 1);
        let (r0, r1) = (y0 * self.w, (y0 + 1).min(self.h - 1) * self.w);
        let (p, q, r, s) = (self.px[r0 + x0], self.px[r0 + x1], self.px[r1 + x0], self.px[r1 + x1]);
        let (a, b, c, d) = ((256 - fx) * (256 - fy), fx * (256 - fy), (256 - fx) * fy, fx * fy);
        std::array::from_fn(|i| ((p[i] as u32 * a + q[i] as u32 * b + r[i] as u32 * c + s[i] as u32 * d + 32768) >> 16) as u8)
    }

    fn half(&self) -> Option<&Texture> {
        self.half
            .get_or_init(|| {
                if self.w < 2 || self.h < 2 {
                    return None;
                }
                let (w, h) = (self.w / 2, self.h / 2);
                let mut px = Vec::with_capacity(w * h);
                for y in 0..h {
                    let top = &self.px[2 * y * self.w..][..2 * w];
                    let bottom = &self.px[(2 * y + 1) * self.w..][..2 * w];
                    px.extend(top.chunks_exact(2).zip(bottom.chunks_exact(2)).map(|(t, b)| -> [u8; 4] {
                        std::array::from_fn(|i| ((t[0][i] as u32 + t[1][i] as u32 + b[0][i] as u32 + b[1][i] as u32 + 2) >> 2) as u8)
                    }));
                }
                Some(Box::new(Texture { w, h, px, smooth: true, half: OnceLock::new() }))
            })
            .as_deref()
    }

    /// The copy to draw `mesh` from, and whether to blend its pixels.
    fn level(&self, mesh: &Mesh, ppp: f32) -> (&Texture, bool) {
        if !self.smooth {
            return (self, false);
        }
        // texture pixels per screen pixel, from the biggest triangle (slivers are imprecise)
        let (mut biggest, mut sx, mut sy) = (0.0f32, 1.0f32, 1.0f32);
        for tri in mesh.indices.chunks_exact(3) {
            let [Some(a), Some(b), Some(c)] = [0, 1, 2].map(|k| mesh.vertices.get(tri[k] as usize)) else { continue };
            let (p, q) = (b.pos - a.pos, c.pos - a.pos);
            let area = p.x * q.y - p.y * q.x;
            if area.abs() > biggest && !(a.uv == b.uv && b.uv == c.uv) {
                biggest = area.abs();
                let (s, t) = (b.uv - a.uv, c.uv - a.uv);
                // how fast u and v change along x and y on screen
                let along = |s: f32, t: f32| (((s * q.y - t * p.y) / area).powi(2) + ((t * p.x - s * q.x) / area).powi(2)).sqrt() / ppp;
                (sx, sy) = (along(s.x, t.x) * self.w as f32, along(s.y, t.y) * self.h as f32);
            }
        }
        if (sx - 1.0).abs() * (self.w as f32) < 1.0 && (sy - 1.0).abs() * (self.h as f32) < 1.0 {
            return (self, false); // shown at its own size
        }
        let (mut t, mut s) = (self, sx.max(sy));
        while s >= 2.0 {
            let Some(h) = t.half() else { break };
            t = h;
            s /= 2.0;
        }
        (t, true)
    }
}

#[inline(always)]
fn modulate(t: [u8; 4], c: [u8; 4]) -> [u8; 4] {
    [mul(t[0], c[0]), mul(t[1], c[1]), mul(t[2], c[2]), mul(t[3], c[3])]
}

pub fn clear(target: &mut Target, rgb: u32) {
    target.buf.fill(rgb);
}

pub fn paint(target: &mut Target, textures: &Textures, prims: &[ClippedPrimitive], ppp: f32) {
    for p in prims {
        let Primitive::Mesh(mesh) = &p.primitive else { continue };
        let Some(tex) = textures.map.get(&mesh.texture_id) else { continue };
        let clip = [
            ((p.clip_rect.min.x * ppp).round().max(0.0) as usize).min(target.w),
            ((p.clip_rect.min.y * ppp).round().max(0.0) as usize).min(target.h),
            ((p.clip_rect.max.x * ppp).round().max(0.0) as usize).min(target.w),
            ((p.clip_rect.max.y * ppp).round().max(0.0) as usize).min(target.h),
        ];
        if clip[0] >= clip[2] || clip[1] >= clip[3] {
            continue;
        }
        let (tex, smooth) = tex.level(mesh, ppp);
        // blending a big picture (a playing video) takes a while: share the rows between cores
        let b = mesh.calc_bounds();
        let y0 = ((b.min.y * ppp).floor().max(clip[1] as f32) as usize).min(clip[3]);
        let y1 = ((b.max.y * ppp).ceil().max(0.0) as usize).clamp(y0, clip[3]);
        let width = (b.width() * ppp).min((clip[2] - clip[0]) as f32) as usize;
        let rows = y1 - y0;
        if smooth && width * rows > 150_000 {
            let n = std::thread::available_parallelism().map_or(1, |n| n.get()).clamp(1, 6);
            let band = rows.div_ceil(n);
            let w = target.w;
            std::thread::scope(|sc| {
                for (k, buf) in target.buf[y0 * w..y1 * w].chunks_mut(band * w).enumerate() {
                    let top = y0 + k * band;
                    let clip = [clip[0], top, clip[2], top + buf.len() / w];
                    sc.spawn(move || draw_mesh(buf, w, top, tex, smooth, mesh, ppp, clip));
                }
            });
        } else {
            draw_mesh(target.buf, target.w, 0, tex, smooth, mesh, ppp, clip);
        }
    }
}

#[derive(Clone, Copy)]
struct V {
    x: f32,
    y: f32,
    u: f32,
    v: f32,
    c: [f32; 4],
}

fn conv(v: &Vertex, ppp: f32) -> V {
    let c = v.color.to_array();
    V {
        x: v.pos.x * ppp,
        y: v.pos.y * ppp,
        u: v.uv.x,
        v: v.uv.y,
        c: [c[0] as f32, c[1] as f32, c[2] as f32, c[3] as f32],
    }
}

/// Tie-breaking rule for pixels exactly on an edge: anti-symmetric, so a pixel on the edge
/// shared by two triangles is drawn by exactly one of them (no double-blended seams).
#[inline(always)]
fn owns_edge(a: &V, b: &V) -> bool {
    a.y > b.y || (a.y == b.y && a.x < b.x)
}

/// Draws onto `buf`, whole rows of a `w` pixels wide screen starting at row `top`.
#[allow(clippy::too_many_arguments)]
fn draw_mesh(buf: &mut [u32], w: usize, top: usize, tex: &Texture, smooth: bool, mesh: &Mesh, ppp: f32, clip: [usize; 4]) {
    for tri in mesh.indices.chunks_exact(3) {
        let (Some(a), Some(b), Some(c)) = (
            mesh.vertices.get(tri[0] as usize),
            mesh.vertices.get(tri[1] as usize),
            mesh.vertices.get(tri[2] as usize),
        ) else {
            continue;
        };
        let solid = a.color == b.color && b.color == c.color && a.uv == b.uv && b.uv == c.uv;
        let (a, mut b, mut c) = (conv(a, ppp), conv(b, ppp), conv(c, ppp));
        let mut area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
        if area.abs() < 1e-8 {
            continue;
        }
        if area < 0.0 {
            std::mem::swap(&mut b, &mut c);
            area = -area;
        }
        let minx = a.x.min(b.x).min(c.x).floor().max(clip[0] as f32) as usize;
        let maxx = (a.x.max(b.x).max(c.x).ceil() as usize).min(clip[2]);
        let miny = a.y.min(b.y).min(c.y).floor().max(clip[1] as f32) as usize;
        let maxy = (a.y.max(b.y).max(c.y).ceil() as usize).min(clip[3]);
        if minx >= maxx || miny >= maxy {
            continue;
        }
        // Work relative to the bounding box: edge functions of window coordinates (a few
        // thousand px at 150% scaling) lose enough f32 precision to pull texture lookups
        // into neighboring glyphs of the font atlas.
        let (ox, oy) = (minx as f32, miny as f32);
        let (mut a, mut b, mut c) = (a, b, c);
        for p in [&mut a, &mut b, &mut c] {
            p.x -= ox;
            p.y -= oy;
        }

        // Edge functions e(p) = A*x + B*y + C, positive inside.
        // e0 is opposite a (edge b->c), e1 opposite b (c->a), e2 opposite c (a->b).
        let edge = |p: &V, q: &V| {
            let ea = p.y - q.y;
            let eb = q.x - p.x;
            let ec = p.x * q.y - p.y * q.x;
            (ea, eb, ec)
        };
        let e = [edge(&b, &c), edge(&c, &a), edge(&a, &b)];
        let own = [owns_edge(&b, &c), owns_edge(&c, &a), owns_edge(&a, &b)];
        let inv_area = 1.0 / area;

        let solid_px = if solid {
            let s = tex.sample(a.u, a.v);
            let col = [a.c[0] as u8, a.c[1] as u8, a.c[2] as u8, a.c[3] as u8];
            Some(modulate(s, col))
        } else {
            None
        };
        if let Some(px) = solid_px {
            if px[3] == 0 && px[0] == 0 && px[1] == 0 && px[2] == 0 {
                continue;
            }
        }

        for y in miny..maxy {
            let py = (y - miny) as f32 + 0.5;
            // Find the span [lo, hi) of x where all edge functions are >= 0.
            let mut lo = 0.0f32;
            let mut hi = (maxx - minx) as f32;
            let mut empty = false;
            for (ea, eb, ec) in e {
                let k = eb * py + ec; // e = ea*x + k
                if ea > 0.0 {
                    lo = lo.max(-k / ea - 0.5 - 1.0);
                } else if ea < 0.0 {
                    hi = hi.min(-k / ea - 0.5 + 2.0);
                } else if k < 0.0 {
                    empty = true;
                }
            }
            if empty || lo >= hi {
                continue;
            }
            let x0 = lo.floor().max(0.0) as usize + minx;
            let x1 = (hi.ceil().max(0.0) as usize + minx).min(maxx);
            let row = (y - top) * w;
            let weights = |x: usize| {
                let px = (x - minx) as f32 + 0.5;
                (
                    e[0].0 * px + e[0].1 * py + e[0].2,
                    e[1].0 * px + e[1].1 * py + e[1].2,
                    e[2].0 * px + e[2].1 * py + e[2].2,
                )
            };
            let inside = |x: usize| {
                let (w0, w1, w2) = weights(x);
                !(w0 < 0.0 || w1 < 0.0 || w2 < 0.0)
                    && !((w0 == 0.0 && !own[0]) || (w1 == 0.0 && !own[1]) || (w2 == 0.0 && !own[2]))
            };
            // Triangles are convex: find the exact span ends, then fill without per-pixel tests.
            let Some(first) = (x0..x1).find(|&x| inside(x)) else { continue };
            let last = (first..x1).rev().find(|&x| inside(x)).unwrap_or(first);
            if let Some(s) = solid_px {
                let span = &mut buf[row + first..=row + last];
                if s[3] == 255 {
                    span.fill((s[0] as u32) << 16 | (s[1] as u32) << 8 | s[2] as u32);
                } else {
                    for d in span {
                        *d = blend(*d, s);
                    }
                }
                continue;
            }
            for x in first..=last {
                let (w0, w1, w2) = weights(x);
                let src = match solid_px {
                    Some(s) => s,
                    None => {
                        let _ = w0;
                        // from vertex a, so weights that don't sum to exactly 1 can't scale the
                        // (large) absolute atlas coordinates
                        let (l1, l2) = (w1 * inv_area, w2 * inv_area);
                        let u = a.u + (b.u - a.u) * l1 + (c.u - a.u) * l2;
                        let v = a.v + (b.v - a.v) * l1 + (c.v - a.v) * l2;
                        let ch = |i: usize| (a.c[i] + (b.c[i] - a.c[i]) * l1 + (c.c[i] - a.c[i]) * l2 + 0.5).clamp(0.0, 255.0) as u8;
                        let col = [ch(0), ch(1), ch(2), ch(3)];
                        let s = if smooth { tex.sample_smooth(u, v) } else { tex.sample(u, v) };
                        if col == [255; 4] { s } else { modulate(s, col) }
                    }
                };
                let d = &mut buf[row + x];
                *d = blend(*d, src);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::epaint::{ClippedShape, Shape, TessellationOptions, Tessellator};
    use egui::{Color32, Pos2, Rect, pos2};

    fn render(center: Pos2) -> Vec<u32> {
        let mut tex = Textures::default();
        // 1x1 white texture standing in for the font atlas
        let img = egui::ColorImage::new([1, 1], vec![Color32::WHITE]);
        tex.set(TextureId::Managed(0), &ImageDelta::full(img, Default::default()));
        let shape = Shape::circle_filled(center, 4.0, Color32::from_rgb(0, 150, 230));
        let clip = Rect::from_min_size(Pos2::ZERO, egui::vec2(20.0, 20.0));
        let mut t = Tessellator::new(1.0, TessellationOptions::default(), [1, 1], vec![]);
        let prims = t.tessellate_shapes(vec![ClippedShape { clip_rect: clip, shape, transform_after_tessellation: Default::default() }]);
        let mut buf = vec![0u32; 400];
        let mut target = Target { buf: &mut buf, w: 20, h: 20 };
        paint(&mut target, &tex, &prims, 1.0);
        buf
    }

    #[test]
    fn small_circles_are_round() {
        for k in 0..10 {
            let c = pos2(10.0 + k as f32 * 0.1, 10.0 + k as f32 * 0.13);
            let buf = render(c);
            let corner = buf[(c.y as usize - 4) * 20 + (c.x as usize - 4)];
            let s: String = (0..20).map(|y| (0..20).map(|x| if buf[y*20+x] & 0xff > 200 { '#' } else if buf[y*20+x] != 0 { '+' } else { '.' }).collect::<String>() + "\n").collect();
            assert!(corner & 0xff < 120, "corner filled at {c:?}\n{s}");
        }
    }

    fn picture(size: [usize; 2], px: Vec<Color32>, shown: f32) -> Vec<u32> {
        let mut tex = Textures::default();
        let id = TextureId::Managed(1);
        tex.set(id, &ImageDelta::full(egui::ColorImage::new(size, px), egui::TextureOptions::LINEAR));
        let mut mesh = Mesh::with_texture(id);
        mesh.add_rect_with_uv(Rect::from_min_size(Pos2::ZERO, egui::vec2(shown, shown)), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        let prims = vec![ClippedPrimitive { clip_rect: Rect::EVERYTHING, primitive: Primitive::Mesh(mesh) }];
        let n = shown as usize;
        let mut buf = vec![0u32; n * n];
        paint(&mut Target { buf: &mut buf, w: n, h: n }, &tex, &prims, 1.0);
        buf
    }

    /// Fine detail blends into its average when a picture is shrunk, it comes out smooth when
    /// enlarged, and stays exact at its own size.
    #[test]
    fn pictures_scale_smoothly() {
        let checks = |n: usize| (0..n * n).map(|i| if (i % n + i / n) % 2 == 0 { Color32::WHITE } else { Color32::BLACK }).collect::<Vec<_>>();
        for shown in [64.0, 40.0, 16.0] {
            for p in picture([128, 128], checks(128), shown) {
                assert!((118..=138).contains(&(p & 0xff)), "{shown}: {p:x}");
            }
        }
        assert!(picture([32, 32], checks(32), 32.0).iter().all(|p| [0, 0xffffff].contains(p)));
        // big enough to be shared between cores: the same picture, without seams
        let wide = picture([600, 600], (0..360_000).map(|i| Color32::from_gray((i / 600 / 3) as u8)).collect(), 500.0);
        assert!((0..500).all(|y| (0..500).all(|x| ((wide[y * 500 + x] & 0xff) as f32 - y as f32 * 0.4).abs() < 1.6)));
        let big = picture([2, 1], vec![Color32::BLACK, Color32::WHITE], 40.0);
        assert!(big[..40].windows(2).all(|w| w[1] >= w[0] && (w[1] & 0xff) - (w[0] & 0xff) < 20), "{:x?}", &big[..40]);
    }

    /// How long a full-window 1080p picture takes (a new one each time, like a video).
    #[test]
    #[ignore = "timing"]
    fn picture_speed() {
        let px = vec![Color32::from_rgb(90, 120, 200); 1920 * 1080];
        for shown in [400.0, 900.0, 1400.0] {
            let t = std::time::Instant::now();
            for _ in 0..10 {
                picture([1920, 1080], px.clone(), shown);
            }
            println!("{shown}: {:?} a frame", t.elapsed() / 10);
        }
    }

    /// A glyph-sized quad far from the window origin, on a wide atlas (like text at 150%
    /// scaling): every pixel must come from its own atlas cell, not a neighbor's.
    #[test]
    fn textured_quads_far_from_the_origin_sample_their_own_cell() {
        let (aw, ah) = (8192usize, 4usize);
        // atlas: white in cells [4000, 4016), red everywhere else
        let px: Vec<Color32> = (0..aw * ah).map(|i| if (4000..4016).contains(&(i % aw)) { Color32::WHITE } else { Color32::RED }).collect();
        let mut tex = Textures::default();
        tex.set(TextureId::Managed(0), &ImageDelta::full(egui::ColorImage::new([aw, ah], px), Default::default()));
        let (w, h) = (2400usize, 1400usize);
        let ppp = 1.5;
        let mut bad = vec![];
        for k in 0..400 {
            // glyph positions in points, with the odd fractions real text has
            let (x, y) = (1000.0 + k as f32 * 1.37 + 0.113, 700.0 + (k % 37) as f32 * 4.71 + 0.291);
            let mut mesh = egui::epaint::Mesh::default();
            let uv = Rect::from_min_max(pos2(4000.0 / aw as f32, 0.0), pos2(4016.0 / aw as f32, 1.0));
            mesh.add_rect_with_uv(Rect::from_min_size(pos2(x, y), egui::vec2(16.0 / ppp, 4.0 / ppp)), uv, Color32::WHITE);
            let prims = vec![egui::epaint::ClippedPrimitive { clip_rect: Rect::from_min_size(Pos2::ZERO, egui::vec2(w as f32, h as f32)), primitive: Primitive::Mesh(mesh) }];
            let mut buf = vec![0u32; w * h];
            let mut target = Target { buf: &mut buf, w, h };
            paint(&mut target, &tex, &prims, ppp);
            if buf.iter().any(|&p| p == 0xff0000) {
                bad.push((x, y));
            }
        }
        assert!(bad.is_empty(), "{} of 400 quads sampled outside their cell, e.g. at {:?}", bad.len(), bad.first());
    }

    /// Every whole pixel of a rounded box is filled, wherever it is: its corners are made of thin
    /// triangles, and rounding errors left holes between those.
    #[test]
    fn round_corners_have_no_holes() {
        let mut tex = Textures::default();
        tex.set(TextureId::Managed(0), &ImageDelta::full(egui::ColorImage::new([1, 1], vec![Color32::WHITE]), Default::default()));
        let (w, h) = (1600, 1000);
        let mut holes = vec![];
        for k in 0..60 {
            let r = Rect::from_min_size(pos2(24.0 + (k * 19) as f32, 13.0 + (k * 14) as f32), egui::vec2(60.0 + (k * 5) as f32, 48.0));
            let radius = [4.0, 8.0, 12.0, 16.0, 20.0, 24.0][k % 6];
            let mut t = Tessellator::new(1.0, TessellationOptions::default(), [1, 1], vec![]);
            let prims = t.tessellate_shapes(vec![ClippedShape { clip_rect: Rect::EVERYTHING, shape: Shape::rect_filled(r, radius, Color32::WHITE), transform_after_tessellation: Default::default() }]);
            let mut buf = vec![0u32; w * h];
            paint(&mut Target { buf: &mut buf, w, h }, &tex, &prims, 1.0);
            for y in r.top() as usize..r.bottom() as usize {
                for x in r.left() as usize..(r.right() as usize).min(w) {
                    // how far the pixel's middle is inside of the box
                    let p = pos2(x as f32 + 0.5, y as f32 + 0.5);
                    let c = pos2(p.x.clamp(r.left() + radius, r.right() - radius), p.y.clamp(r.top() + radius, r.bottom() - radius));
                    let straight = p.x == c.x || p.y == c.y;
                    if radius - p.distance(c) > if straight { 0.49 } else { 0.8 } && buf[y * w + x] != 0xffffff {
                        holes.push((k, x, y));
                    }
                }
            }
        }
        assert!(holes.is_empty(), "{} holes, the first at {:?}", holes.len(), holes[0]);
    }
}
