//! The app icon, drawn in code (no image files or decoders needed).

/// RGBA pixels of a `size`×`size` chat-bubble icon: a green round bubble with a tail and
/// three white dots.
pub fn rgba(size: usize) -> (Vec<u8>, u32, u32) {
    let k = 64.0 / size as f32; // work in 64-unit design coordinates
    let mut px = vec![0u8; size * size * 4];
    let green = [0x25, 0xd3, 0x66];
    let (cx, cy, rad) = (33.0f32, 30.0f32, 26.0f32);
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = ((x as f32 + 0.5) * k, (y as f32 + 0.5) * k);
            let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
            // tail: a triangle at the bottom left
            let tail = {
                let (ax, ay, bx, by, qx, qy) = (6.0f32, 60.0f32, 14.0f32, 40.0f32, 28.0f32, 52.0f32);
                let s = |px: f32, py: f32, x1: f32, y1: f32, x2: f32, y2: f32| (px - x2) * (y1 - y2) - (x1 - x2) * (py - y2);
                let d1 = s(fx, fy, ax, ay, bx, by);
                let d2 = s(fx, fy, bx, by, qx, qy);
                let d3 = s(fx, fy, qx, qy, ax, ay);
                !((d1 < 0.0 || d2 < 0.0 || d3 < 0.0) && (d1 > 0.0 || d2 > 0.0 || d3 > 0.0))
            };
            if d > rad && !tail {
                continue;
            }
            let i = (y * size + x) * 4;
            let dot = [21.0f32, 33.0, 45.0].iter().any(|&dx| ((fx - dx).powi(2) + (fy - cy).powi(2)).sqrt() <= 4.2);
            let c = if dot { [0xff, 0xff, 0xff] } else { green };
            px[i..i + 3].copy_from_slice(&c);
            px[i + 3] = 255;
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
    fn crc() {
        assert_eq!(super::crc32(b"IEND"), 0xae42_6082);
    }
}
