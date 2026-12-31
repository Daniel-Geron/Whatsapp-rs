//! Image decoding (thumbnails, avatars, the photo viewer) and download paths.

use std::path::PathBuf;

/// Decodes JPEG / PNG / WebP / GIF bytes, scaled down so the longer side is at most `max`.
pub fn decode(bytes: &[u8], max: u32) -> Option<egui::ColorImage> {
    let img = load(bytes)?;
    let img = if img.width() > max || img.height() > max { img.thumbnail(max, max) } else { img };
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

/// (width, height, small JPEG preview) for an image we send.
pub fn thumbnail(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let img = load(bytes)?;
    let (w, h) = (img.width(), img.height());
    let t = img.thumbnail(72, 72).to_rgb8();
    let mut out = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 60).encode_image(&t).ok()?;
    Some((w, h, out))
}

/// Windows' own Downloads folder: the user may have moved it to another disk, so it isn't always
/// the one in their user folder.
fn downloads_dir() -> PathBuf {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    // (tests stay out of the real one)
    if !cfg!(test) && !crate::sys::headless() {
        // SAFETY: on success it's a text that ends in a zero and is ours to free
        if let Ok(p) = unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) } {
            let d = PathBuf::from(unsafe { p.to_hstring() }.to_os_string());
            unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
            if d.is_dir() {
                return d;
            }
        }
    }
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(|| ".".into());
    let d = home.join("Downloads");
    if d.is_dir() { d } else { home }
}

/// Decodes an image that may come from anyone, refusing one so big that decoding it would
/// eat gigabytes (a tiny file can claim to be 60000 x 60000 pixels).
pub fn load(bytes: &[u8]) -> Option<image::DynamicImage> {
    let mut r = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    r.limits(limits());
    r.decode().ok()
}

/// Puts a photo or sticker file on the clipboard (an animated sticker gives its first frame).
/// Decoding and encoding a big photo takes a moment: call it off the UI thread.
pub fn copy_image_file(path: &std::path::Path) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let img = load(&bytes).ok_or("it isn't a picture this app can read")?;
    copy_rgba(img.to_rgba8())
}

/// Puts a picture already in memory on the clipboard (`--demo`'s made-up stickers).
pub fn copy_color_image(img: &egui::ColorImage) -> Result<(), String> {
    let px: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
    let rgba = image::RgbaImage::from_raw(img.width() as u32, img.height() as u32, px).ok_or("bad picture")?;
    copy_rgba(rgba)
}

/// The clipboard gets it as a PNG, which keeps a sticker's see-through parts in apps that take
/// one, and as a Windows bitmap for the rest. In the window-less test mode it's saved as
/// `copied.png` in the test folder instead, so a test never touches the real clipboard.
fn copy_rgba(img: image::RgbaImage) -> Result<(), String> {
    if let Some(dir) = crate::sys::test_dir() {
        img.save(dir.join("copied.png")).map_err(|e| e.to_string())?;
        crate::sys::test_note("copied.txt", &format!("[picture {}x{}]", img.width(), img.height()));
        return Ok(());
    }
    let (width, height) = (img.width() as usize, img.height() as usize);
    let data = arboard::ImageData { width, height, bytes: img.into_raw().into() };
    arboard::Clipboard::new().and_then(|mut c| c.set_image(data)).map_err(|e| e.to_string())
}

fn limits() -> image::Limits {
    let mut l = image::Limits::default();
    l.max_image_width = Some(16384);
    l.max_image_height = Some(16384);
    l.max_alloc = Some(256 << 20);
    l
}

/// Invisible direction marks, which can make "invoice\u{202e}fdp.exe" look like "invoiceexe.pdf".
pub fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{200e}' | '\u{200f}' | '\u{061c}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// A file name someone sent, without direction marks or control characters, for showing.
pub fn display_file_name(name: &str) -> String {
    name.chars().filter(|&c| !is_bidi_control(c) && !c.is_control()).collect()
}

/// A file name someone sent, made safe to save on Windows: no folders, no direction marks,
/// no device names like CON or NUL, no trailing dots or spaces, not absurdly long.
pub fn clean_file_name(name: &str) -> String {
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let clean: String = display_file_name(name).chars().map(|c| if r#"<>:"/\|?*"#.contains(c) { '_' } else { c }).collect();
    let mut clean = clean.trim().trim_end_matches(['.', ' ']).trim_start_matches('.').trim().to_string();
    if clean.is_empty() {
        clean = "file".into();
    }
    let stem = clean.split('.').next().unwrap_or("").trim_end().to_uppercase();
    let numbered = |p: &str| stem.strip_prefix(p).is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"));
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || numbered("COM") || numbered("LPT") {
        clean.insert(0, '_');
    }
    if clean.chars().count() > 180 {
        let ext = clean.rsplit_once('.').map(|(_, e)| e).filter(|e| e.chars().count() <= 10).map(|e| format!(".{e}")).unwrap_or_default();
        let keep = 180 - ext.chars().count();
        clean = clean.chars().take(keep).collect::<String>().trim_end_matches(['.', ' ']).to_string() + &ext;
    }
    clean
}

/// Files that run code (or can) when opened: programs, scripts, shortcuts, installers,
/// disk images, macro documents, web pages.
pub fn is_risky(path: &std::path::Path) -> bool {
    const RISKY: &[&str] = &[
        "exe", "com", "scr", "pif", "bat", "cmd", "msi", "msp", "mst", "msix", "msixbundle", "appx", "appxbundle", "appinstaller",
        "application", "appref-ms", "ps1", "psm1", "psd1", "ps1xml", "psc1", "vb", "vbs", "vbe", "js", "jse", "wsf", "wsh", "wsc", "ws",
        "hta", "lnk", "url", "website", "scf", "reg", "inf", "cpl", "msc", "jar", "jnlp", "dll", "ocx", "sys", "drv", "gadget", "chm",
        "hlp", "iso", "img", "vhd", "vhdx", "settingcontent-ms", "library-ms", "searchconnector-ms", "diagcab", "xll", "xlam", "ppam",
        "docm", "dotm", "xlsm", "xltm", "pptm", "potm", "sldm", "ade", "adp", "mde", "accde", "mda", "mdb", "ins", "isp", "sct", "shs",
        "shb", "msh", "msh1", "msh2", "mshxml", "py", "pyw", "pl", "rb", "sh", "html", "htm", "xht", "xhtml", "mht", "mhtml", "shtml",
        "svg", "xml", "xsl", "theme", "themepack", "cer", "crt", "der",
    ];
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let name = name.trim_end_matches(['.', ' ']);
    name.rsplit_once('.').is_some_and(|(_, e)| RISKY.contains(&e))
}

/// Marks a downloaded file as coming from the internet (the "Mark of the Web" browsers add),
/// so SmartScreen and Office's Protected View treat it with suspicion.
pub fn mark_from_internet(path: &std::path::Path) {
    let mut ads = path.as_os_str().to_owned();
    ads.push(":Zone.Identifier");
    let _ = std::fs::write(ads, "[ZoneTransfer]\r\nZoneId=3\r\n");
}

/// Opens a file, except one that could run code: that one is shown selected in its folder
/// instead, so a received "photo.jpg.exe" can't run from one click. True if it was opened.
pub fn open_file(path: &std::path::Path) -> bool {
    if crate::sys::test_note("opened.txt", &path.display().to_string()) {
        return !is_risky(path);
    }
    if is_risky(path) {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
        false
    } else {
        let _ = open::that_detached(path);
        true
    }
}

/// `Downloads\name`, or `name (1)` etc. if that exists.
pub fn unique_download_path(name: &str) -> PathBuf {
    let clean = clean_file_name(name);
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

/// What WhatsApp needs to know about a video: its size as shown (rotation applied), its
/// length, and whether phones can play it (H.264 video, AAC or no audio).
#[derive(Debug, PartialEq)]
pub struct VideoInfo {
    pub w: u32,
    pub h: u32,
    pub seconds: u32,
    pub playable: bool,
}

/// Reads an MP4 / MOV file's boxes for its size, length and codecs.
pub fn mp4_info(b: &[u8]) -> Option<VideoInfo> {
    fn boxes(b: &[u8]) -> impl Iterator<Item = (&[u8; 4], &[u8])> {
        let mut at = 0usize;
        std::iter::from_fn(move || {
            let head = b.get(at..at + 8)?;
            let mut size = u32::from_be_bytes(head[..4].try_into().unwrap()) as usize;
            let kind: &[u8; 4] = head[4..8].try_into().unwrap();
            let mut start = at + 8;
            if size == 1 {
                size = u64::from_be_bytes(b.get(at + 8..at + 16)?.try_into().unwrap()) as usize;
                start = at + 16;
            } else if size == 0 {
                size = b.len() - at;
            }
            let end = at.checked_add(size).filter(|&e| e <= b.len() && size >= start - at)?;
            at = end;
            Some((kind, &b[start..end]))
        })
    }
    let find = |b: &'_ [u8], k: &[u8; 4]| -> Option<Vec<u8>> { boxes(b).find(|(t, _)| *t == k).map(|(_, c)| c.to_vec()) };
    let u32_at = |b: &[u8], i: usize| b.get(i..i + 4).map(|s| u32::from_be_bytes(s.try_into().unwrap()));
    let u64_at = |b: &[u8], i: usize| b.get(i..i + 8).map(|s| u64::from_be_bytes(s.try_into().unwrap()));

    let moov = find(b, b"moov")?;
    let mvhd = find(&moov, b"mvhd")?;
    let (scale, dur) = if mvhd[0] == 1 { (u32_at(&mvhd, 20)? as u64, u64_at(&mvhd, 24)?) } else { (u32_at(&mvhd, 12)? as u64, u32_at(&mvhd, 16)? as u64) };
    let seconds = if scale > 0 { (dur as f64 / scale as f64).round() as u32 } else { 0 };
    let (mut w, mut h, mut video_ok, mut audio_ok, mut has_video) = (0, 0, true, true, false);
    for (t, trak) in boxes(&moov) {
        if t != b"trak" {
            continue;
        }
        let Some(mdia) = find(trak, b"mdia") else { continue };
        let handler = find(&mdia, b"hdlr").and_then(|h| h.get(8..12).map(|s| s.to_vec())).unwrap_or_default();
        let codec = find(&mdia, b"minf")
            .and_then(|m| find(&m, b"stbl"))
            .and_then(|s| find(&s, b"stsd"))
            .and_then(|s| s.get(12..16).map(|c| c.to_vec()))
            .unwrap_or_default();
        match handler.as_slice() {
            b"vide" if !has_video => {
                has_video = true;
                video_ok = codec == b"avc1" || codec == b"avc3";
                if let Some(tkhd) = find(trak, b"tkhd") {
                    // the matrix says if the picture is turned 90 degrees (phones film that way)
                    let m = if tkhd[0] == 1 { 52 } else { 40 };
                    let (a, bb) = (u32_at(&tkhd, m).unwrap_or(0x10000), u32_at(&tkhd, m + 4).unwrap_or(0));
                    let (tw, th) = (u32_at(&tkhd, m + 36).unwrap_or(0) >> 16, u32_at(&tkhd, m + 40).unwrap_or(0) >> 16);
                    (w, h) = if a == 0 && bb != 0 { (th, tw) } else { (tw, th) };
                }
            }
            b"soun" => audio_ok &= codec == b"mp4a",
            _ => {}
        }
    }
    has_video.then_some(VideoInfo { w, h, seconds, playable: video_ok && audio_ok })
}

/// A small JPEG of a video's first frame, from Windows' own thumbnailer (the one Explorer
/// uses). None if Windows can't read the video.
pub fn video_thumbnail(path: &std::path::Path) -> Option<Vec<u8>> {
    video_frame(path, 320, 70)
}

fn video_frame(path: &std::path::Path, side: u32, quality: u8) -> Option<Vec<u8>> {
    let path = path.to_path_buf();
    // the shell wants a single-threaded COM apartment, so a thread of its own
    let (w, h, bgra) = std::thread::spawn(move || crate::sys::shell_thumbnail(&path, side as i32)).join().ok()??;
    let rgb: Vec<u8> = bgra.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
    let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(w, h, rgb)?);
    let img = if w > side || h > side { img.thumbnail(side, side) } else { img };
    let mut out = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality).encode_image(&img.to_rgb8()).ok()?;
    Some(out)
}

/// Saves a sharp frame of a video on this PC for its bubble, like [`save_preview`].
pub fn save_video_preview(key: &str, path: &std::path::Path) -> bool {
    video_frame(path, 800, 88).is_some_and(|jpg| write_preview(key, &jpg))
}

/// Where a received photo, video or file is kept once opened in the app, so it opens again
/// without the network: `%APPDATA%\whatsapp-rs\media\<chat_id>.<ext>`. Downloads only gets
/// a copy when asked.
pub fn cache_file(key: &str, name: &str, kind: crate::store::Kind) -> PathBuf {
    use crate::store::Kind;
    let dir = crate::store::data_dir().join("media");
    let _ = std::fs::create_dir_all(&dir);
    let safe: String = key.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .filter(|e| !e.is_empty() && e.len() <= 8 && e.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or_else(|| match kind {
            Kind::Image => "jpg",
            Kind::Video | Kind::Gif => "mp4",
            Kind::Sticker => "webp",
            Kind::Audio | Kind::Voice => "m4a",
            _ => "bin",
        }.to_string());
    let path = dir.join(format!("{safe}.{ext}"));
    touch(&path);
    path
}

/// Marks a cached file as just used, so the cache cleanup keeps it.
fn touch(path: &std::path::Path) {
    if let Ok(f) = std::fs::OpenOptions::new().write(true).open(path) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }
}

/// Clears old files out of the media caches, once at startup (on its own thread): opened
/// media not used for 30 days (and the oldest beyond 2 GB), photo previews after 90 days.
/// Stickers stay (favorites and the picker use them).
pub fn prune_caches() {
    let day = 86400;
    let base = crate::store::data_dir();
    let freed = prune_dir(&base.join("media"), 30 * day, 2 << 30) + prune_dir(&base.join("previews"), 90 * day, 512 << 20);
    if freed > 0 {
        log::info!("cache cleanup freed {} MB", freed >> 20);
    }
}

/// Deletes files older than `max_age` seconds, then the oldest until the folder is under
/// `max_bytes`. Returns the bytes freed.
fn prune_dir(dir: &std::path::Path, max_age: u64, max_bytes: u64) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    let now = std::time::SystemTime::now();
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok().filter(|m| m.is_file())?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    files.sort_by_key(|(t, ..)| *t);
    let mut total: u64 = files.iter().map(|(_, n, _)| n).sum();
    let mut freed = 0;
    for (t, n, path) in files {
        let age = now.duration_since(t).map(|d| d.as_secs()).unwrap_or(0);
        if age < max_age && total <= max_bytes {
            break; // sorted oldest first: everything after is newer
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= n;
            freed += n;
        }
    }
    freed
}

fn ext_of(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

/// A video file the in-app player can try (Windows decides what it can actually play).
pub fn is_video_name(name: &str) -> bool {
    matches!(ext_of(name).as_str(), "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "wmv" | "3gp")
}

/// A sound file that plays inline, like a voice message.
pub fn is_audio_name(name: &str) -> bool {
    matches!(ext_of(name).as_str(), "mp3" | "m4a" | "aac" | "ogg" | "opus" | "oga" | "wav" | "flac")
}

/// Where a photo's bubble-sized copy is kept: `%APPDATA%\whatsapp-rs\previews\<chat_id>.jpg`.
pub fn preview_path(key: &str) -> PathBuf {
    let dir = crate::store::data_dir().join("previews");
    let _ = std::fs::create_dir_all(&dir);
    let safe: String = key.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let path = dir.join(format!("{safe}.jpg"));
    touch(&path);
    path
}

/// Saves a sharp copy of a photo, small enough for its bubble (on high-DPI screens too).
pub fn save_preview(key: &str, bytes: &[u8]) -> bool {
    let Some(img) = load(bytes) else { return false };
    let img = if img.width() > 800 || img.height() > 800 { img.resize(800, 800, image::imageops::FilterType::Triangle) } else { img };
    let mut out = vec![];
    if image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88).encode_image(&img.to_rgb8()).is_err() {
        return false;
    }
    write_preview(key, &out)
}

fn write_preview(key: &str, jpg: &[u8]) -> bool {
    let path = preview_path(key);
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, jpg).is_ok() && std::fs::rename(&tmp, &path).is_ok()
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
    use image::ImageDecoder;
    let mut dec = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(bytes)).ok()?;
    dec.set_limits(limits()).ok()?;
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
    /// Picked with Attach → Document: they go as files, photos too.
    pub doc: bool,
}

/// The audio WhatsApp's apps play as audio (by file type, and Opus inside an Ogg): the
/// message's mimetype. Anything else goes as a file.
pub fn audio_mime(ext: &str, data: &[u8]) -> Option<&'static str> {
    match ext {
        "mp3" => Some("audio/mpeg"),
        "m4a" => Some("audio/mp4"),
        "aac" => Some("audio/aac"),
        "amr" => Some("audio/amr"),
        "ogg" | "opus" if data.len() > 36 && data[..data.len().min(512)].windows(8).any(|w| w == b"OpusHead") => Some("audio/ogg; codecs=opus"),
        _ => None,
    }
}

/// Will this file go as audio (by its name; an Ogg is taken to be Opus)?
pub fn sends_as_audio(path: &std::path::Path) -> bool {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "mp3" | "m4a" | "aac" | "amr" | "ogg" | "opus")
}

/// SHA-256 in hex: how stickers are named in the sticker cache.
pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// A sticker made from a picture (Attach → New sticker): 512×512 WebP, the whole picture
/// fitted in with see-through margins, or with `fill` the middle of it cut square. Returns the
/// file and what it looks like.
pub fn make_sticker(bytes: &[u8], fill: bool) -> Result<(Vec<u8>, egui::ColorImage), String> {
    const S: u32 = 512;
    let img = load(bytes).ok_or("That isn't a picture this app can read.")?;
    let img = if fill { img.resize_to_fill(S, S, image::imageops::FilterType::Lanczos3) } else { img.resize(S, S, image::imageops::FilterType::Lanczos3) };
    let mut canvas = image::RgbaImage::new(S, S);
    image::imageops::overlay(&mut canvas, &img.to_rgba8(), ((S - img.width()) / 2) as i64, ((S - img.height()) / 2) as i64);
    let encode = |c: &image::RgbaImage| -> Result<Vec<u8>, String> {
        let mut out = vec![];
        image::codecs::webp::WebPEncoder::new_lossless(&mut out).encode(c.as_raw(), S, S, image::ExtendedColorType::Rgba8).map_err(|e| e.to_string())?;
        Ok(out)
    };
    let mut webp = encode(&canvas)?;
    // the encoder here is lossless: a photo comes out big, so fewer shades of each color make
    // it small enough for a sticker (WhatsApp's own stay well under 1 MB)
    for bits in [6u8, 5, 4] {
        if webp.len() <= 300 << 10 {
            break;
        }
        let mask = 0xffu8 << (8 - bits);
        let mut c = canvas.clone();
        for p in c.pixels_mut() {
            for v in &mut p.0[..3] {
                *v = (*v & mask) | (*v >> bits);
            }
        }
        webp = encode(&c)?;
    }
    let preview = egui::ColorImage::from_rgba_unmultiplied([S as usize, S as usize], canvas.as_raw());
    Ok((webp, preview))
}

pub fn is_photo(p: &std::path::Path) -> bool {
    let e = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    matches!(e.as_str(), "jpg" | "jpeg" | "png" | "webp" | "bmp" | "gif")
}

pub fn stage_files(files: Vec<std::path::PathBuf>) -> Staged {
    let preview = files.iter().find(|p| is_photo(p)).and_then(|p| std::fs::read(p).ok()).and_then(|b| decode(&b, 900));
    Staged { files, preview, doc: false }
}

/// Where pasted images are written before they are sent.
pub fn paste_dir() -> std::path::PathBuf {
    std::env::temp_dir().join("whatsapp-rs-paste")
}

/// A pasted image, saved as a JPEG (transparent parts become white, like WhatsApp does).
pub fn stage_image(img: &egui::ColorImage) -> Option<Staged> {
    stage_jpeg(img, "Pasted image")
}

/// A photo taken with the camera (Attach → Camera).
pub fn stage_photo(img: &egui::ColorImage) -> Option<Staged> {
    stage_jpeg(img, "Photo")
}

fn stage_jpeg(img: &egui::ColorImage, name: &str) -> Option<Staged> {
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
    let path = dir.join(format!("{name} {}.jpg", chrono::Local::now().format("%Y-%m-%d %H.%M.%S%.3f")));
    std::fs::write(&path, &out).ok()?;
    Some(Staged { preview: decode(&out, 900), files: vec![path], doc: false })
}

#[cfg(test)]
mod tests {
    #[test]
    fn audio_that_plays_and_stickers_made_here() {
        assert_eq!(super::audio_mime("mp3", b""), Some("audio/mpeg"));
        assert_eq!(super::audio_mime("m4a", b""), Some("audio/mp4"));
        assert_eq!(super::audio_mime("wav", b""), None);
        let mut ogg = b"OggS".to_vec();
        ogg.resize(28, 0);
        assert_eq!(super::audio_mime("ogg", &ogg), None, "Vorbis doesn't play as audio on the phone");
        ogg.extend_from_slice(b"OpusHead\x01\x02");
        ogg.resize(80, 0);
        assert_eq!(super::audio_mime("ogg", &ogg), Some("audio/ogg; codecs=opus"));
        assert!(super::sends_as_audio(std::path::Path::new("a/Song.MP3")));
        assert!(!super::sends_as_audio(std::path::Path::new("a/notes.wav")));
        assert_eq!(super::sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");

        // a wide picture: fitted in with see-through bands, or cut square
        let mut png = vec![];
        image::RgbImage::from_pixel(200, 100, image::Rgb([200, 30, 30])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let (webp, fit) = super::make_sticker(&png, false).unwrap();
        assert_eq!(fit.size(), [512, 512]);
        assert_eq!(fit.pixels()[0].a(), 0, "the band above is see-through");
        assert_eq!(fit.pixels()[256 * 512 + 256].a(), 255);
        let back = super::load(&webp).unwrap();
        assert_eq!((back.width(), back.height()), (512, 512));
        let (_, fill) = super::make_sticker(&png, true).unwrap();
        assert_eq!(fill.pixels()[0].a(), 255, "cut square: no bands");
    }

    #[test]
    fn cache_cleanup_removes_old_and_oversized_files() {
        let dir = std::env::temp_dir().join(format!("wrs-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let day = std::time::Duration::from_secs(86400);
        let now = std::time::SystemTime::now();
        for (name, age, size) in [("old", 40, 10), ("mid", 5, 600), ("new", 1, 600), ("today", 0, 10)] {
            let p = dir.join(name);
            std::fs::write(&p, vec![0u8; size]).unwrap();
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(now - day * age).unwrap();
        }
        // "old" is past 30 days; then "mid" goes to get under 1000 bytes
        assert_eq!(super::prune_dir(&dir, 30 * 86400, 1000), 610);
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, ["new", "today"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    use std::path::Path;

    #[test]
    fn received_file_names_are_made_safe() {
        let c = super::clean_file_name;
        assert_eq!(c("report.pdf"), "report.pdf");
        assert_eq!(c("..\\..\\Startup\\evil.bat"), "evil.bat");
        assert_eq!(c("../../x.txt"), "x.txt");
        assert_eq!(c(".."), "file");
        assert_eq!(c("   "), "file");
        assert_eq!(c("CON"), "_CON");
        assert_eq!(c("nul.txt"), "_nul.txt");
        assert_eq!(c("com1.jpg"), "_com1.jpg");
        assert_eq!(c("console.txt"), "console.txt");
        assert_eq!(c("photo.jpg.  "), "photo.jpg");
        assert_eq!(c("a:b?.txt"), "a_b_.txt");
        assert_eq!(c("invoice\u{202e}fdp.exe"), "invoicefdp.exe");
        assert_eq!(c("שלום.docx"), "שלום.docx");
        let long = c(&format!("{}.pdf", "a".repeat(400)));
        assert!(long.ends_with(".pdf") && long.chars().count() == 180);
    }

    #[test]
    fn programs_are_risky_documents_are_not() {
        for n in ["setup.exe", "photo.jpg.exe", "x.BAT", "a.lnk", "run.ps1", "page.html", "macro.docm", "disk.iso", "evil.exe. ", "s.js"] {
            assert!(super::is_risky(Path::new(n)), "{n}");
        }
        for n in ["report.pdf", "song.mp3", "pic.jpeg", "notes.txt", "sheet.xlsx", "doc.docx", "noext", "video.mp4", "archive.zip"] {
            assert!(!super::is_risky(Path::new(n)), "{n}");
        }
    }

    fn bx(kind: &[u8; 4], content: &[u8]) -> Vec<u8> {
        let mut v = ((content.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(content);
        v
    }

    fn trak(handler: &[u8; 4], codec: &[u8; 4], size: Option<(u32, u32, bool)>) -> Vec<u8> {
        let mut t = vec![];
        if let Some((w, h, turned)) = size {
            let mut tkhd = vec![0u8; 84];
            let (a, b) = if turned { (0u32, 0x10000u32) } else { (0x10000, 0) };
            tkhd[40..44].copy_from_slice(&a.to_be_bytes());
            tkhd[44..48].copy_from_slice(&b.to_be_bytes());
            tkhd[76..80].copy_from_slice(&(w << 16).to_be_bytes());
            tkhd[80..84].copy_from_slice(&(h << 16).to_be_bytes());
            t.extend(bx(b"tkhd", &tkhd));
        }
        let mut hdlr = vec![0u8; 24];
        hdlr[8..12].copy_from_slice(handler);
        let mut stsd = vec![0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 16];
        stsd.extend_from_slice(codec);
        stsd.extend_from_slice(&[0; 8]);
        let stbl = bx(b"stbl", &bx(b"stsd", &stsd));
        let mdia = [bx(b"hdlr", &hdlr), bx(b"minf", &stbl)].concat();
        t.extend(bx(b"mdia", &mdia));
        bx(b"trak", &t)
    }

    fn mp4(video: &[u8; 4], audio: &[u8; 4], turned: bool) -> Vec<u8> {
        let mut mvhd = vec![0u8; 100];
        mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
        mvhd[16..20].copy_from_slice(&3400u32.to_be_bytes());
        let moov = [bx(b"mvhd", &mvhd), trak(b"vide", video, Some((1920, 1080, turned))), trak(b"soun", audio, None)].concat();
        [bx(b"ftyp", b"isom\0\0\0\0isom"), bx(b"mdat", &[0; 32]), bx(b"moov", &moov)].concat()
    }

    #[test]
    fn reads_video_size_length_and_codecs() {
        use super::{VideoInfo, mp4_info};
        assert_eq!(mp4_info(&mp4(b"avc1", b"mp4a", false)), Some(VideoInfo { w: 1920, h: 1080, seconds: 3, playable: true }));
        // filmed upright on a phone: stored sideways with a 90 degree turn
        assert_eq!(mp4_info(&mp4(b"avc1", b"mp4a", true)), Some(VideoInfo { w: 1080, h: 1920, seconds: 3, playable: true }));
        assert!(!mp4_info(&mp4(b"hvc1", b"mp4a", false)).unwrap().playable);
        assert!(!mp4_info(&mp4(b"avc1", b"Opus", false)).unwrap().playable);
        assert_eq!(mp4_info(b"not a video at all"), None);
        let mut cut = mp4(b"avc1", b"mp4a", false);
        cut.truncate(cut.len() - 30);
        let _ = mp4_info(&cut);
    }

    /// Real files: `WRS_VIDEOS=a.mp4;b.mp4 cargo test real_videos -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_videos() {
        for p in std::env::var("WRS_VIDEOS").unwrap_or_default().split(';').filter(|p| !p.is_empty()) {
            let b = std::fs::read(p).unwrap();
            let thumb = super::video_thumbnail(Path::new(p));
            if let Some(t) = &thumb {
                std::fs::write(format!("{p}.jpg"), t).unwrap();
            }
            std::fs::write(format!("{p}.800.jpg"), super::video_frame(Path::new(p), 800, 88).unwrap()).unwrap();
            println!("{p}: {:?} thumbnail {:?} bytes", super::mp4_info(&b), thumb.map(|t| t.len()));
        }
    }

    #[test]
    fn huge_images_are_refused() {
        use image::ImageEncoder;
        // a valid 1x1 PNG, then the same with a header claiming 60000x60000 pixels
        let mut png = vec![];
        image::codecs::png::PngEncoder::new(&mut png).write_image(&[0, 0, 0, 255], 1, 1, image::ExtendedColorType::Rgba8).unwrap();
        assert!(super::load(&png).is_some());
        png[16..20].copy_from_slice(&60000u32.to_be_bytes());
        png[20..24].copy_from_slice(&60000u32.to_be_bytes());
        assert!(super::load(&png).is_none());
    }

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

/// A picture made square (the middle of it) and `side` pixels big, as a JPEG: what WhatsApp
/// takes for profile and group photos.
pub fn square_jpeg(bytes: &[u8], side: u32) -> Result<Vec<u8>, String> {
    let img = image::load_from_memory(bytes).map_err(|_| "That file isn't a picture WhatsApp-rs can read.".to_string())?;
    let (w, h) = (img.width(), img.height());
    let k = w.min(h);
    let sq = img.crop_imm((w - k) / 2, (h - k) / 2, k, k);
    let out = if k > side { sq.resize_exact(side, side, image::imageops::FilterType::Lanczos3) } else { sq };
    let mut jpeg = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90).encode_image(&out.to_rgb8()).map_err(|e| e.to_string())?;
    Ok(jpeg)
}
