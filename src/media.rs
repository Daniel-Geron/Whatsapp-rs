//! Image decoding (thumbnails, avatars, the photo viewer) and download paths.

use std::path::PathBuf;

/// Decodes JPEG / PNG / WebP / GIF bytes, scaled down so the longer side is at most `max`.
pub fn decode(bytes: &[u8], max: u32) -> Option<egui::ColorImage> {
    let img = image::load_from_memory(bytes).ok()?;
    let img = if img.width() > max || img.height() > max { img.thumbnail(max, max) } else { img };
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

/// (width, height, small JPEG preview) for an image we send.
pub fn thumbnail(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let img = image::load_from_memory(bytes).ok()?;
    let (w, h) = (img.width(), img.height());
    let t = img.thumbnail(72, 72).to_rgb8();
    let mut out = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 60).encode_image(&t).ok()?;
    Some((w, h, out))
}

fn downloads_dir() -> PathBuf {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(|| ".".into());
    let d = home.join("Downloads");
    if d.is_dir() { d } else { home }
}

/// `Downloads\name`, or `name (1)` etc. if that exists.
pub fn unique_download_path(name: &str) -> PathBuf {
    let clean: String = name.chars().map(|c| if r#"<>:"/\|?*"#.contains(c) || c.is_control() { '_' } else { c }).collect();
    let clean = if clean.trim().is_empty() { "file".to_string() } else { clean };
    let dir = downloads_dir();
    let p = dir.join(&clean);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (clean.clone(), String::new()),
    };
    (1..).map(|i| dir.join(format!("{stem} ({i}){ext}"))).find(|p| !p.exists()).unwrap()
}

pub fn human_size(n: u64) -> String {
    match n {
        0 => String::new(),
        n if n < 1024 => format!("{n} B"),
        n if n < 1024 * 1024 => format!("{:.0} kB", n as f64 / 1024.0),
        n => format!("{:.1} MB", n as f64 / 1048576.0),
    }
}

/// Where a sticker is cached: `%APPDATA%\whatsapp-rs\stickers\<sha256>.webp`.
pub fn sticker_path(hash: &str) -> std::path::PathBuf {
    let dir = crate::store::data_dir().join("stickers");
    let _ = std::fs::create_dir_all(&dir);
    dir.join(format!("{hash}.webp"))
}

/// An animated WebP has the animation flag in its VP8X header.
/// The frames of an animated WebP (each the whole picture), scaled to fit `max`, with how
/// long each shows in milliseconds. At most `limit` frames.
pub fn decode_frames(bytes: &[u8], max: u32, limit: usize) -> Option<Vec<(egui::ColorImage, u32)>> {
    use image::AnimationDecoder;
    let dec = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(bytes)).ok()?;
    let mut out = vec![];
    for f in dec.into_frames().take(limit) {
        let f = f.ok()?;
        let (n, d) = f.delay().numer_denom_ms();
        let ms = (n / d.max(1)).max(20);
        let img = image::DynamicImage::ImageRgba8(f.into_buffer());
        let img = if img.width() > max || img.height() > max { img.thumbnail(max, max) } else { img };
        let rgba = img.to_rgba8();
        let size = [rgba.width() as usize, rgba.height() as usize];
        out.push((egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()), ms));
    }
    (out.len() > 1).then_some(out)
}

pub fn webp_animated(b: &[u8]) -> bool {
    b.len() > 21 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" && &b[12..16] == b"VP8X" && b[20] & 0x02 != 0
}

/// Files waiting to be sent, with a preview of the first photo.
pub struct Staged {
    pub files: Vec<std::path::PathBuf>,
    pub preview: Option<egui::ColorImage>,
}

fn is_photo(p: &std::path::Path) -> bool {
    let e = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    matches!(e.as_str(), "jpg" | "jpeg" | "png" | "webp" | "bmp" | "gif")
}

pub fn stage_files(files: Vec<std::path::PathBuf>) -> Staged {
    let preview = files.iter().find(|p| is_photo(p)).and_then(|p| std::fs::read(p).ok()).and_then(|b| decode(&b, 900));
    Staged { files, preview }
}

/// Where pasted images are written before they are sent.
pub fn paste_dir() -> std::path::PathBuf {
    std::env::temp_dir().join("whatsapp-rs-paste")
}

/// A pasted image, saved as a JPEG (transparent parts become white, like WhatsApp does).
pub fn stage_image(img: &egui::ColorImage) -> Option<Staged> {
    let [w, h] = img.size();
    let mut rgb = image::RgbImage::new(w as u32, h as u32);
    for (px, c) in rgb.pixels_mut().zip(img.pixels()) {
        // egui colors are premultiplied, so "over white" is just adding the missing alpha
        let a = 255 - c.a();
        *px = image::Rgb([c.r().saturating_add(a), c.g().saturating_add(a), c.b().saturating_add(a)]);
    }
    let mut out = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90).encode_image(&rgb).ok()?;
    let dir = paste_dir();
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("Pasted image {}.jpg", chrono::Local::now().format("%Y-%m-%d %H.%M.%S%.3f")));
    std::fs::write(&path, &out).ok()?;
    Some(Staged { preview: decode(&out, 900), files: vec![path] })
}

#[cfg(test)]
mod tests {
    #[test]
    fn pasted_image_becomes_jpeg_on_white() {
        let mut px = vec![egui::Color32::TRANSPARENT; 40 * 30];
        px[0] = egui::Color32::from_rgb(255, 0, 0);
        let s = super::stage_image(&egui::ColorImage::new([40, 30], px)).unwrap();
        let img = image::open(&s.files[0]).unwrap().to_rgb8();
        assert_eq!((img.width(), img.height()), (40, 30));
        let p = img.get_pixel(20, 20);
        assert!(p[0] > 240 && p[1] > 240 && p[2] > 240, "transparent became {p:?}");
        assert!(s.preview.is_some());
        let _ = std::fs::remove_file(&s.files[0]);
    }

    #[test]
    #[ignore = "reads the local sticker cache"]
    fn decodes_cached_animated_stickers() {
        let dir = crate::store::data_dir().join("stickers");
        let (mut n, mut frames) = (0, 0);
        let t = std::time::Instant::now();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let b = std::fs::read(e.path()).unwrap();
            if super::webp_animated(&b) {
                match super::decode_frames(&b, 192, 240) {
                    Some(f) => {
                        n += 1;
                        frames += f.len();
                    }
                    None => {
                        use image::AnimationDecoder;
                        let d = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(&b[..]));
                        let why = match d {
                            Err(e) => format!("open: {e}"),
                            Ok(d) => d.into_frames().enumerate().find_map(|(i, f)| f.err().map(|e| format!("frame {i}: {e}"))).unwrap_or("one frame".into()),
                        };
                        println!("FAIL {:?}: {why}", e.path().file_name().unwrap());
                    }
                }
            }
        }
        println!("{n} animated stickers, {frames} frames, {:?}", t.elapsed());
    }
}
