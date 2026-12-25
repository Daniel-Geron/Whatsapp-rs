//! Playing videos and GIFs inside the app.
//!
//! Windows' Media Foundation decodes the picture (H.264 and whatever else Windows can play)
//! on a thread of its own, a few frames ahead; the sound is decoded by Symphonia and played
//! by [`crate::audio::Player`]. The app's own clock decides which frame shows, and the sound
//! is started, paused and moved along with it.

use egui::{ColorImage, TextureHandle};
use std::collections::VecDeque;
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, SyncSender};
use std::time::{Duration, Instant};

/// Longest side of a frame as shown; bigger videos are scaled down while decoding.
const MAX_SIDE: u32 = 1920;
/// Frames decoded ahead of the one on screen (a 1080p frame is 8 MB).
const AHEAD: usize = 4;

/// The size a video is decoded at: its own, unless that's past [`MAX_SIDE`]. Even numbers,
/// which the converter needs.
fn decode_size(w: u32, h: u32) -> (u32, u32) {
    let long = w.max(h).max(1);
    if long <= MAX_SIDE {
        return (w, h);
    }
    let k = |v: u32| (((v as u64 * MAX_SIDE as u64 + long as u64 / 2) / long as u64) as u32 & !1).max(2);
    (k(w), k(h))
}

struct Frame {
    generation: u32,
    /// Seconds from the start; None marks the end of the video.
    t: Option<f32>,
    img: Option<ColorImage>,
}

enum Cmd {
    Seek(u32, f32),
}

pub struct Video {
    pub w: u32,
    pub h: u32,
    pub duration: f32,
    pub looping: bool,
    pub tex: Option<TextureHandle>,
    frames: Receiver<Frame>,
    cmd: Sender<Cmd>,
    queue: VecDeque<Frame>,
    generation: u32,
    /// Position when the clock last started or stopped, and when it started (None: paused).
    base: f32,
    started: Option<Instant>,
    /// After a seek while paused: show the first frame at the new place.
    want_frame: bool,
    ended: bool,
    audio: Option<crate::audio::Player>,
    pub muted: bool,
}

impl Video {
    /// Opens a video and starts playing it.
    pub fn open(path: &Path, looping: bool) -> Result<Video, String> {
        let (ftx, frames) = std::sync::mpsc::sync_channel::<Frame>(AHEAD);
        let (cmd, crx) = std::sync::mpsc::channel::<Cmd>();
        let (itx, irx) = std::sync::mpsc::channel::<Result<(u32, u32, f32), String>>();
        let path = path.to_path_buf();
        std::thread::Builder::new()
            .name("video".into())
            .spawn(move || decode_thread(&path, itx, ftx, crx))
            .map_err(|e| e.to_string())?;
        let (w, h, duration) = irx.recv_timeout(Duration::from_secs(10)).map_err(|_| "The video didn't open.".to_string())??;
        Ok(Video {
            w,
            h,
            duration,
            looping,
            tex: None,
            frames,
            cmd,
            queue: VecDeque::new(),
            generation: 0,
            base: 0.0,
            started: Some(Instant::now()),
            want_frame: true,
            ended: false,
            audio: None,
            muted: false,
        })
    }

    /// Adds the video's sound, joining at the current position.
    pub fn attach_audio(&mut self, pcm: crate::audio::Pcm) {
        if self.muted {
            return;
        }
        if let Ok(p) = crate::audio::Player::start(String::new(), String::new(), pcm, 1.0) {
            let d = p.duration();
            let t = self.position();
            if t > 0.05 && d > 0.0 {
                p.seek((t / d).min(1.0));
            }
            if self.paused() {
                p.toggle();
            }
            self.audio = Some(p);
        }
    }

    /// Where playback is, for showing (never past the end).
    pub fn position(&self) -> f32 {
        let t = self.clock();
        if self.duration > 0.0 { t.min(self.duration) } else { t }
    }

    /// The running clock, which may pass the stated length: the last frames can be stamped
    /// a little after it.
    fn clock(&self) -> f32 {
        self.base + self.started.map_or(0.0, |s| s.elapsed().as_secs_f32())
    }

    pub fn paused(&self) -> bool {
        self.started.is_none()
    }

    /// It played to the end (and doesn't loop).
    pub fn ended(&self) -> bool {
        self.ended
    }

    pub fn toggle(&mut self) {
        if self.ended {
            self.seek(0.0);
            self.play();
        } else if self.paused() {
            self.play();
        } else {
            self.pause();
        }
    }

    fn play(&mut self) {
        if self.started.is_none() {
            self.started = Some(Instant::now());
            if let Some(a) = &self.audio {
                if a.paused() {
                    a.toggle();
                }
            }
        }
    }

    fn pause(&mut self) {
        if self.started.is_some() {
            self.base = self.position();
            self.started = None;
            if let Some(a) = &self.audio {
                if !a.paused() {
                    a.toggle();
                }
            }
        }
    }

    /// Jumps to `t` seconds.
    pub fn seek(&mut self, t: f32) {
        let t = t.clamp(0.0, self.duration.max(0.0));
        self.generation = self.generation.wrapping_add(1);
        let _ = self.cmd.send(Cmd::Seek(self.generation, t));
        self.queue.clear();
        self.base = t;
        if self.started.is_some() {
            self.started = Some(Instant::now());
        }
        self.want_frame = true;
        self.ended = false;
        if let Some(a) = &self.audio {
            let d = a.duration();
            if d > 0.0 {
                a.seek((t / d).min(0.999));
            }
            // a sound that had finished stops its stream; start it again from the new place
            if a.finished() {
                self.audio = None;
            }
        }
    }

    /// Takes in decoded frames and puts the one due now on the texture. Call every frame
    /// while the video shows.
    pub fn update(&mut self, ctx: &egui::Context, name: &str) {
        let mut gone = false;
        while self.queue.len() < AHEAD {
            match self.frames.try_recv() {
                Ok(f) if f.generation == self.generation => self.queue.push_back(f),
                Ok(_) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    gone = true;
                    break;
                }
                Err(_) => break,
            }
        }
        let now = self.clock();
        // the decoder stopped (an error), or nothing came long after the end: it's over
        if self.queue.is_empty() && !self.paused() && (gone || (self.duration > 0.0 && now > self.duration + 1.0)) {
            if gone {
                // nothing left to loop back to
                self.looping = false;
            }
            self.finish();
            return;
        }
        let mut show: Option<ColorImage> = None;
        while let Some(f) = self.queue.front() {
            match f.t {
                None => {
                    if show.is_none() && !self.want_frame {
                        self.queue.pop_front();
                        self.finish();
                    }
                    break;
                }
                Some(t) if t <= now + 0.005 || self.want_frame && show.is_none() && t > now => {
                    let f = self.queue.pop_front().unwrap();
                    show = f.img;
                    if t > now {
                        break;
                    }
                }
                Some(_) => break,
            }
        }
        if let Some(img) = show {
            self.want_frame = false;
            match &mut self.tex {
                Some(t) if t.size() == img.size() => t.set(img, egui::TextureOptions::LINEAR),
                _ => self.tex = Some(ctx.load_texture(name, img, egui::TextureOptions::LINEAR)),
            }
        }
        if !self.paused() || self.want_frame {
            let next = self.queue.front().and_then(|f| f.t).map_or(0.01, |t| (t - self.clock()).max(0.004));
            ctx.request_repaint_after(Duration::from_secs_f32(next.min(0.05)));
        }
    }

    fn finish(&mut self) {
        if self.looping {
            self.seek(0.0);
            self.play();
        } else {
            self.pause();
            self.base = self.duration;
            self.ended = true;
        }
    }
}

// ------------------------------------------------------------------ Media Foundation

fn decode_thread(path: &Path, info: Sender<Result<(u32, u32, f32), String>>, frames: SyncSender<Frame>, cmds: Receiver<Cmd>) {
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        if MFStartup(MF_VERSION, MFSTARTUP_LITE).is_err() {
            let _ = info.send(Err("Windows can't play videos here (Media Foundation is missing).".into()));
            return;
        }
        let r = run(path, &info, &frames, &cmds);
        if let Err(e) = r {
            log::warn!("video: {e}");
            let _ = info.send(Err(format!("Can't play this video: {e}")));
        }
        let _ = MFShutdown();
        if com {
            CoUninitialize();
        }
    }
}

unsafe fn run(path: &Path, info: &Sender<Result<(u32, u32, f32), String>>, frames: &SyncSender<Frame>, cmds: &Receiver<Cmd>) -> windows::core::Result<()> {
    use windows::Win32::Media::MediaFoundation::*;
    unsafe {
        let mut attrs: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs, 2)?;
        let attrs = attrs.unwrap();
        // converts the decoder's YUV to RGB, and scales and deinterlaces where needed
        attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        let url = windows::core::HSTRING::from(path.as_os_str());
        let reader = MFCreateSourceReaderFromURL(&url, &attrs)?;
        let video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(video, true)?;
        let native = reader.GetNativeMediaType(video, 0)?;
        let rotation = native.GetUINT32(&MF_MT_VIDEO_ROTATION).unwrap_or(0);
        let packed = native.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let (nw, nh) = ((packed >> 32) as u32, packed as u32);
        let (ow, oh) = decode_size(nw, nh);
        let want = MFCreateMediaType()?;
        want.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        want.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        want.SetUINT64(&MF_MT_FRAME_SIZE, ((ow as u64) << 32) | oh as u64)?;
        if reader.SetCurrentMediaType(video, None, &want).is_err() {
            // no scaling on this machine: full size, then
            want.DeleteItem(&MF_MT_FRAME_SIZE)?;
            reader.SetCurrentMediaType(video, None, &want)?;
        }
        let cur = reader.GetCurrentMediaType(video)?;
        let packed = cur.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let (w, h) = ((packed >> 32) as u32, packed as u32);
        let stride = cur.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32).unwrap_or((w * 4) as i32);
        let duration = reader
            .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
            .map(|v| v.Anonymous.Anonymous.Anonymous.uhVal as f64 / 1e7)
            .unwrap_or(0.0) as f32;
        let turned = rotation == 90 || rotation == 270;
        let _ = info.send(Ok(if turned { (h, w, duration) } else { (w, h, duration) }));

        let mut generation = 0u32;
        loop {
            // a seek: the frames before it are of no use any more
            let mut seek = None;
            while let Ok(Cmd::Seek(g, t)) = cmds.try_recv() {
                seek = Some((g, t));
            }
            if let Some((g, t)) = seek {
                generation = g;
                set_position(&reader, t)?;
            }
            let mut flags = 0u32;
            let mut ts = 0i64;
            let mut sample: Option<IMFSample> = None;
            reader.ReadSample(video, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample))?;
            if flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 | MF_SOURCE_READERF_ERROR.0 as u32) != 0 {
                if frames.send(Frame { generation, t: None, img: None }).is_err() {
                    return Ok(());
                }
                // wait to be sent somewhere else (or closed)
                match cmds.recv() {
                    Ok(Cmd::Seek(g, t)) => {
                        generation = g;
                        set_position(&reader, t)?;
                        continue;
                    }
                    Err(_) => return Ok(()),
                }
            }
            let Some(sample) = sample else { continue };
            let buf = sample.ConvertToContiguousBuffer()?;
            let mut p = std::ptr::null_mut();
            let mut len = 0u32;
            buf.Lock(&mut p, None, Some(&mut len))?;
            let data = std::slice::from_raw_parts(p, len as usize);
            let img = to_image(data, w, h, stride, rotation);
            let _ = buf.Unlock();
            if frames.send(Frame { generation, t: Some(ts as f32 / 1e7), img: Some(img) }).is_err() {
                return Ok(());
            }
        }
    }
}

unsafe fn set_position(reader: &windows::Win32::Media::MediaFoundation::IMFSourceReader, t: f32) -> windows::core::Result<()> {
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::System::Variant::VT_I8;
    unsafe {
        let mut v = PROPVARIANT::default();
        (*v.Anonymous.Anonymous).vt = VT_I8;
        (*v.Anonymous.Anonymous).Anonymous.hVal = (t as f64 * 1e7) as i64;
        reader.SetCurrentPosition(&windows::core::GUID::zeroed(), &v)
    }
}

/// BGRX rows (bottom-up when `stride` is negative) to an upright RGBA picture.
fn to_image(data: &[u8], w: u32, h: u32, stride: i32, rotation: u32) -> ColorImage {
    let (w, h) = (w as usize, h as usize);
    let pitch = stride.unsigned_abs() as usize;
    let pitch = if pitch >= w * 4 && pitch * h <= data.len() { pitch } else { (data.len() / h.max(1)).max(w * 4) };
    let px = |x: usize, y: usize| -> egui::Color32 {
        let row = if stride < 0 { h - 1 - y } else { y };
        let i = row * pitch + x * 4;
        match data.get(i..i + 3) {
            Some(b) => egui::Color32::from_rgb(b[2], b[1], b[0]),
            None => egui::Color32::BLACK,
        }
    };
    let (ow, oh) = if rotation == 90 || rotation == 270 { (h, w) } else { (w, h) };
    let mut out = Vec::with_capacity(ow * oh);
    if !matches!(rotation, 90 | 180 | 270) && pitch * h <= data.len() {
        // the usual case, a whole row at a time (1080p has to keep up)
        for y in 0..h {
            let row = if stride < 0 { h - 1 - y } else { y };
            out.extend(data[row * pitch..][..w * 4].chunks_exact(4).map(|b| egui::Color32::from_rgb(b[2], b[1], b[0])));
        }
        return ColorImage::new([ow, oh], out);
    }
    for y in 0..oh {
        for x in 0..ow {
            out.push(match rotation {
                // the stored picture turned clockwise by this much to stand upright
                90 => px(y, h - 1 - x),
                180 => px(w - 1 - x, h - 1 - y),
                270 => px(w - 1 - y, x),
                _ => px(x, y),
            });
        }
    }
    ColorImage::new([ow, oh], out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn videos_keep_their_resolution() {
        assert_eq!(decode_size(1920, 1080), (1920, 1080));
        assert_eq!(decode_size(1080, 1920), (1080, 1920));
        assert_eq!(decode_size(478, 850), (478, 850));
        assert_eq!(decode_size(3840, 2160), (1920, 1080));
        assert_eq!(decode_size(2560, 1440), (1920, 1080));
    }

    #[test]
    fn frames_convert_either_way_up() {
        // 2x2, BGRX, with the rows padded to 12 bytes
        let px = |v: u8| [v, 0, 255 - v, 0];
        let mut d = vec![];
        for r in [[1, 2], [3, 4]] {
            d.extend(px(r[0]));
            d.extend(px(r[1]));
            d.extend([9; 4]);
        }
        let blue = |i: &ColorImage| i.pixels().iter().map(|p| p.b()).collect::<Vec<_>>();
        assert_eq!(blue(&to_image(&d, 2, 2, 12, 0)), [1, 2, 3, 4]);
        assert_eq!(blue(&to_image(&d, 2, 2, -12, 0)), [3, 4, 1, 2]);
        assert_eq!(blue(&to_image(&d, 2, 2, 12, 180)), [4, 3, 2, 1]);
    }

    /// A real file: `WRS_VIDEO=a.mp4 cargo test real_playback -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_playback() {
        let v = Video::open(Path::new(&std::env::var("WRS_VIDEO").unwrap()), false).unwrap();
        let start = Instant::now();
        let mut n = 0;
        while let Ok(f) = v.frames.recv() {
            let Some(img) = f.img else { break };
            assert_eq!(img.size(), [v.w as usize, v.h as usize]);
            n += 1;
        }
        println!("{}x{}, {:.1} s: {n} frames in {:.2} s", v.w, v.h, v.duration, start.elapsed().as_secs_f32());
    }
}