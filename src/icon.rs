//! The app icon, drawn in code (no image files or decoders needed).

type V = (f32, f32);

fn len(x: f32, y: f32) -> f32 {
    (x * x + y * y).sqrt()
}

/// Signed distance to a rounded rectangle centred at `c` with half-size `h` and corner `r`.
fn rounded_rect(p: V, c: V, h: V, r: f32) -> f32 {
    let (qx, qy) = ((p.0 - c.0).abs() - h.0 + r, (p.1 - c.1).abs() - h.1 + r);
    len(qx.max(0.0), qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

/// Approximate signed distance to an ellipse.
fn ellipse(p: V, c: V, r: V) -> f32 {
    (len((p.0 - c.0) / r.0, (p.1 - c.1) / r.1) - 1.0) * r.0.min(r.1)
}

/// Signed distance to a triangle.
fn triangle(p: V, a: V, b: V, c: V) -> f32 {
    let edge = |a: V, b: V| {
        let (ex, ey) = (b.0 - a.0, b.1 - a.1);
        let (wx, wy) = (p.0 - a.0, p.1 - a.1);
        let t = ((wx * ex + wy * ey) / (ex * ex + ey * ey)).clamp(0.0, 1.0);
        let d = len(wx - ex * t, wy - ey * t);
        (d, ex * wy - ey * wx)
    };
    let (e0, e1, e2) = (edge(a, b), edge(b, c), edge(c, a));
    let d = e0.0.min(e1.0).min(e2.0);
    let inside = (e0.1 >= 0.0 && e1.1 >= 0.0 && e2.1 >= 0.0) || (e0.1 <= 0.0 && e1.1 <= 0.0 && e2.1 <= 0.0);
    if inside { -d } else { d }
}

/// Union that rounds the seam between two shapes over `k` units.
fn smooth_union(a: f32, b: f32, k: f32) -> f32 {
    let h = (0.5 + 0.5 * (b - a) / k).clamp(0.0, 1.0);
    b + (a - b) * h - k * h * (1.0 - h)
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// Blends `col` over `dst` with coverage `a`.
fn over(dst: &mut [f32; 4], col: [f32; 3], a: f32) {
    let out = a + dst[3] * (1.0 - a);
    if out > 0.0 {
        for i in 0..3 {
            dst[i] = (col[i] * a + dst[i] * dst[3] * (1.0 - a)) / out;
        }
    }
    dst[3] = out;
}

/// RGBA pixels of the `size`×`size` app icon: a rounded green tile with a soft gradient and
/// a white chat bubble holding three green dots. Shapes are signed-distance fields, so every
/// size gets anti-aliased edges without supersampling.
pub fn rgba(size: usize) -> (Vec<u8>, u32, u32) {
    draw(size, true)
}

/// Where the three dots sit in the 64×64 design: x centres, y centre, radius and colour. The
/// welcome screen draws the icon without them ([`draw`] with `dots: false`) and animates them.
pub const DOTS: ([f32; 3], f32, f32, [u8; 3]) = ([22.5, 32.0, 41.5], 30.5, 3.4, [0x12, 0xa1, 0x5c]);

pub fn draw(size: usize, dots: bool) -> (Vec<u8>, u32, u32) {
    let k = 64.0 / size as f32; // design units per pixel (the design is 64×64)
    let cover = |d: f32| (0.5 - d / k).clamp(0.0, 1.0);
    let small = size <= 24;
    // the bubble: an ellipse with a curved tail at the bottom left
    let bubble = |p: V| {
        let body = ellipse(p, (32.0, 30.5), (20.0, 17.5));
        let tail = triangle(p, (13.5, 50.0), (17.5, 38.5), (26.5, 45.0)) - 0.8;
        smooth_union(body, tail, 5.0)
    };
    let top = [0x5c as f32, 0xe6 as f32, 0x8f as f32];
    let bottom = [0x0b as f32, 0x93 as f32, 0x55 as f32];
    let dot_col = DOTS.3.map(|c| c as f32);
    // tiny icons get bigger dots so they don't vanish
    let dot_r = if small { 3.6f32.max(1.0 * k) } else { DOTS.2 };
    let mut px = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let p = ((x as f32 + 0.5) * k, (y as f32 + 0.5) * k);
            let mut c = [0.0f32; 4];
            // tile, with a diagonal gradient and a faint light at the top
            let tile = rounded_rect(p, (32.0, 32.0), (30.0, 30.0), 14.0);
            let t = ((p.0 * 0.35 + p.1) / 86.0).clamp(0.0, 1.0);
            let mut col = mix(top, bottom, t);
            if !small {
                let glow = (1.0 - len(p.0 - 22.0, p.1 - 6.0) / 40.0).max(0.0);
                col = mix(col, [255.0; 3], glow * glow * 0.22);
            }
            over(&mut c, col, cover(tile));
            if !small {
                // soft shadow under the bubble
                let s = bubble((p.0, p.1 - 2.2));
                let a = (1.0 - (s + 1.0) / 4.0).clamp(0.0, 1.0);
                over(&mut c, [0.0, 60.0, 30.0], a * a * 0.28 * cover(tile));
            }
            over(&mut c, [255.0; 3], cover(bubble(p)));
            for dx in DOTS.0.into_iter().filter(|_| dots) {
                over(&mut c, dot_col, cover(len(p.0 - dx, p.1 - DOTS.1) - dot_r));
            }
            let i = (y * size + x) * 4;
            for j in 0..3 {
                px[i + j] = c[j].round().clamp(0.0, 255.0) as u8;
            }
            px[i + 3] = (c[3] * 255.0).round() as u8;
        }
    }
    (px, size as u32, size as u32)
}

// ------------------------------------------------------------------ tiny PNG encoder

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xffff_ffffu32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

/// Uncompressed ("stored" deflate) RGBA PNG.
pub fn png(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
    let mut raw = Vec::with_capacity((w * 4 + 1) as usize * h as usize);
    for row in rgba.chunks_exact(w as usize * 4) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut z = vec![0x78, 0x01];
    let chunks: Vec<&[u8]> = raw.chunks(65535).collect();
    for (i, c) in chunks.iter().enumerate() {
        z.push((i + 1 == chunks.len()) as u8);
        let n = c.len() as u16;
        z.extend_from_slice(&n.to_le_bytes());
        z.extend_from_slice(&(!n).to_le_bytes());
        z.extend_from_slice(c);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());

    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut chunk = |kind: &[u8], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc32(&body).to_be_bytes());
    };
    let mut ihdr = vec![];
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn edges_are_smooth_and_corners_clear() {
        let (px, w, _) = super::rgba(64);
        let alpha = |x: usize, y: usize| px[(y * w as usize + x) * 4 + 3];
        assert_eq!(alpha(0, 0), 0);
        assert_eq!(alpha(32, 32), 255);
        // the rounded corners have partly covered (anti-aliased) pixels
        assert!(px.chunks(4).filter(|p| (1..255).contains(&p[3])).count() > 20);
    }

    #[test]
    fn crc() {
        assert_eq!(super::crc32(b"IEND"), 0xae42_6082);
    }
}
