//! Video in calls. whatsapp-rust carries H.264 and never touches pixels, so this is the rest:
//! the webcam through Media Foundation, Windows' own H.264 encoder for your picture
//! (Constrained Baseline, as WhatsApp sends, 15 frames a second) and its H.264 decoder for
//! the other person's. Pictures for the screen are shared with the UI thread.

use egui::{Color32, ColorImage};
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use whatsapp_rust::async_channel;
use whatsapp_rust::voip::VideoFrame;
use windows::Win32::Media::MediaFoundation::*;
use windows::core::{GUID, Interface};

const FPS: u32 = 15;
const BITRATE: u32 = 700_000;

/// The call asked for a whole picture (a keyframe) from our encoder.
static KEYFRAME: AtomicBool = AtomicBool::new(false);
/// Our decoder lost its place: ask the other side for a whole picture.
static PEER_KEYFRAME: AtomicBool = AtomicBool::new(false);

pub fn want_keyframe() {
    KEYFRAME.store(true, Ordering::Relaxed);
}

pub fn take_peer_keyframe() -> bool {
    PEER_KEYFRAME.swap(false, Ordering::Relaxed)
}

/// The newest picture, for the UI; `seq` goes up with each new one.
#[derive(Default)]
pub struct Picture {
    pub seq: u64,
    pub img: Option<ColorImage>,
}

pub type Shared = Arc<Mutex<Picture>>;
type Wake = Arc<dyn Fn() + Send + Sync>;

fn put(shared: &Shared, img: ColorImage, wake: &Wake) {
    if let Ok(mut p) = shared.lock() {
        p.seq += 1;
        p.img = Some(img);
    }
    wake();
}

/// Runs `f` on a thread of its own with COM and Media Foundation started.
fn mf_thread(name: &str, f: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    std::thread::Builder::new().name(name.into()).spawn(move || unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let mf = MFStartup(MF_VERSION, MFSTARTUP_LITE).is_ok();
        f();
        if mf {
            let _ = MFShutdown();
        }
        if com {
            CoUninitialize();
        }
    })?;
    Ok(())
}

// ------------------------------------------------------------------ your camera

/// The webcam, encoding what it sees. Stops when dropped.
pub struct Camera {
    stop: Arc<AtomicBool>,
    /// What you look like to them (mirrored, as in a mirror).
    pub preview: Shared,
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Camera {
    /// Opens the webcam (a moving test picture with `WRS_TEST_CAMERA` set) and returns the
    /// H.264 access units for the call.
    pub fn open(wake: Wake) -> Result<(Camera, async_channel::Receiver<Vec<u8>>), String> {
        let (tx, rx) = async_channel::bounded::<Vec<u8>>(8);
        let stop = Arc::new(AtomicBool::new(false));
        let preview: Shared = Arc::default();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let (s, p) = (stop.clone(), preview.clone());
        mf_thread("camera", move || {
            if let Err(e) = unsafe { capture(&s, &p, &tx, &ready_tx, &wake) } {
                log::warn!("camera: {e}");
                let _ = ready_tx.send(Err(e));
            }
        })
        .map_err(|e| e.to_string())?;
        ready_rx.recv_timeout(Duration::from_secs(10)).map_err(|_| "The camera didn't answer.".to_string())??;
        Ok((Camera { stop, preview }, rx))
    }
}

impl Camera {
    /// The webcam for a photo (Attach → Camera): a bigger picture and nothing encoded. The
    /// preview is mirrored, as for calls; the photo itself isn't (see `app.rs`).
    pub fn photo(wake: Wake) -> Result<Camera, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let preview: Shared = Arc::default();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let (s, p) = (stop.clone(), preview.clone());
        mf_thread("photo-camera", move || {
            if let Err(e) = unsafe { photo_capture(&s, &p, &ready_tx, &wake) } {
                log::warn!("camera: {e}");
                let _ = ready_tx.send(Err(e));
            }
        })
        .map_err(|e| e.to_string())?;
        ready_rx.recv_timeout(Duration::from_secs(10)).map_err(|_| "The camera didn't answer.".to_string())??;
        Ok(Camera { stop, preview })
    }
}

unsafe fn photo_capture(stop: &AtomicBool, preview: &Shared, ready: &std::sync::mpsc::Sender<Result<(), String>>, wake: &Wake) -> Result<(), String> {
    unsafe {
        let test = std::env::var_os("WRS_TEST_CAMERA").is_some() || crate::sys::headless();
        let webcam = if test { None } else { Some(open_webcam(1280)?) };
        let (w, h, stride) = webcam.as_ref().map_or((640, 480, 640), |c| (c.w, c.h, c.stride));
        let _ = ready.send(Ok(()));
        let start = Instant::now();
        let (mut last, mut n) = (-1.0f64, 0u64);
        let mut packed = vec![];
        while !stop.load(Ordering::Relaxed) {
            let t = match &webcam {
                Some(c) => {
                    let Some(t) = c.read(&mut packed)? else { continue };
                    t
                }
                None => {
                    let due = Duration::from_secs_f64(n as f64 / FPS as f64);
                    if let Some(wait) = due.checked_sub(start.elapsed()) {
                        std::thread::sleep(wait);
                    }
                    test_picture(&mut packed, w, h, n);
                    n += 1;
                    start.elapsed().as_secs_f64()
                }
            };
            // a picture to look at, not a video: 20 a second is plenty
            if t - last < 0.045 {
                continue;
            }
            last = t;
            put(preview, nv12_to_image(&tight_nv12(&packed, w, h, stride), w, h, w, 0, true), wake);
        }
        Ok(())
    }
}

unsafe fn capture(stop: &AtomicBool, preview: &Shared, tx: &async_channel::Sender<Vec<u8>>, ready: &std::sync::mpsc::Sender<Result<(), String>>, wake: &Wake) -> Result<(), String> {
    unsafe {
        // (the window-less test mode never turns the real webcam on)
        let test = std::env::var_os("WRS_TEST_CAMERA").is_some() || crate::sys::headless();
        let webcam = if test { None } else { Some(open_webcam(640)?) };
        let (w, h, stride) = webcam.as_ref().map_or((640, 480, 640), |c| (c.w, c.h, c.stride));
        let mut enc = Encoder::new(w, h).map_err(|e| format!("Windows' video encoder isn't available here ({e})."))?;
        let _ = ready.send(Ok(()));
        let start = Instant::now();
        let (mut last, mut n) = (-1.0f64, 0u64);
        let mut packed = vec![];
        while !stop.load(Ordering::Relaxed) && !tx.is_closed() {
            let t = match &webcam {
                Some(c) => {
                    let Some(t) = c.read(&mut packed)? else { continue };
                    t
                }
                None => {
                    // the test picture, on the clock
                    let due = Duration::from_secs_f64(n as f64 / FPS as f64);
                    if let Some(wait) = due.checked_sub(start.elapsed()) {
                        std::thread::sleep(wait);
                    }
                    test_picture(&mut packed, w, h, n);
                    start.elapsed().as_secs_f64()
                }
            };
            // the camera may run at 30: every other frame, then
            if t - last < 0.9 / FPS as f64 {
                continue;
            }
            last = t;
            let nv12 = tight_nv12(&packed, w, h, stride);
            put(preview, nv12_to_image(&nv12, w, h, w, 0, true), wake);
            let key = KEYFRAME.swap(false, Ordering::Relaxed) || n == 0;
            match enc.encode(&nv12, n, key) {
                Ok(units) => {
                    for au in units {
                        // a full queue means the call isn't taking them; the next keyframe
                        // starts over cleanly
                        if tx.try_send(au).is_err() {
                            KEYFRAME.store(true, Ordering::Relaxed);
                        }
                    }
                }
                Err(e) => log::warn!("camera: encoding: {e}"),
            }
            n += 1;
        }
        Ok(())
    }
}

/// NV12 with rows exactly `w` wide (what the encoder takes).
fn tight_nv12(data: &[u8], w: u32, h: u32, stride: u32) -> Vec<u8> {
    let (w, h, s) = (w as usize, h as usize, stride as usize);
    if s == w || data.len() < s * h * 3 / 2 {
        let mut v = data.to_vec();
        v.resize(w * h * 3 / 2, 128);
        return v;
    }
    let mut out = Vec::with_capacity(w * h * 3 / 2);
    for y in 0..h {
        out.extend_from_slice(&data[y * s..y * s + w]);
    }
    for y in 0..h / 2 {
        out.extend_from_slice(&data[s * h + y * s..s * h + y * s + w]);
    }
    out
}

/// Colour bars that drift, and a square that bounces: something to see without a camera.
fn test_picture(out: &mut Vec<u8>, w: u32, h: u32, n: u64) {
    let (w, h) = (w as usize, h as usize);
    out.clear();
    out.resize(w * h * 3 / 2, 0);
    let shift = (n as usize * 4) % w;
    let (bx, by) = {
        let t = n as f32 / FPS as f32;
        let x = ((t * 0.7).sin() * 0.5 + 0.5) * (w - 120) as f32;
        let y = ((t * 1.1).cos() * 0.5 + 0.5) * (h - 120) as f32;
        (x as usize, y as usize)
    };
    let bars = [(235u8, 128u8, 128u8), (210, 16, 146), (170, 166, 16), (145, 54, 34), (106, 202, 222), (81, 90, 240), (41, 240, 110), (16, 128, 128)];
    for y in 0..h {
        for x in 0..w {
            let inside = (bx..bx + 120).contains(&x) && (by..by + 120).contains(&y);
            let b = bars[((x + shift) * bars.len() / w) % bars.len()];
            out[y * w + x] = if inside { 235 } else { b.0 };
            if y % 2 == 0 && x % 2 == 0 {
                let i = w * h + (y / 2) * w + x;
                let (u, v) = if inside { (128, 128) } else { (b.1, b.2) };
                out[i] = u;
                out[i + 1] = v;
            }
        }
    }
}

struct Webcam {
    reader: IMFSourceReader,
    _source: IMFMediaSource,
    w: u32,
    h: u32,
    stride: u32,
}

fn pack(a: u32, b: u32) -> u64 {
    ((a as u64) << 32) | b as u64
}

/// The first camera, giving NV12 `tw` pixels wide (in the camera's own shape).
unsafe fn open_webcam(tw: u32) -> Result<Webcam, String> {
    use windows::Win32::System::Com::CoTaskMemFree;
    unsafe {
        let blocked = |e: windows::core::Error| {
            log::warn!("camera: {e}");
            "Can't use the camera. Another app may be using it, or Windows' privacy settings may be blocking it (Settings → Privacy & security → Camera).".to_string()
        };
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 1).map_err(blocked)?;
        let attrs = attrs.ok_or("no attributes")?;
        attrs.SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID).map_err(blocked)?;
        let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0u32;
        MFEnumDeviceSources(&attrs, &mut list, &mut count).map_err(blocked)?;
        if list.is_null() || count == 0 {
            return Err("No camera found.".into());
        }
        let devices = std::slice::from_raw_parts_mut(list, count as usize);
        let first = devices[0].take();
        for d in devices.iter_mut() {
            drop(d.take());
        }
        CoTaskMemFree(Some(list as *const _));
        let source: IMFMediaSource = first.ok_or("No camera found.")?.ActivateObject().map_err(blocked)?;
        let mut ra = None;
        MFCreateAttributes(&mut ra, 1).map_err(blocked)?;
        let ra = ra.ok_or("no attributes")?;
        // converts whatever the camera gives (YUY2, MJPEG…) to NV12, at the size asked
        ra.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1).map_err(blocked)?;
        let reader = MFCreateSourceReaderFromMediaSource(&source, &ra).map_err(blocked)?;
        let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        // the camera's biggest picture decides its shape (and how big a photo can be)
        let native = reader.GetNativeMediaType(stream, 0).map_err(blocked)?;
        let mut size = native.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(pack(640, 480));
        for i in 1..64 {
            let Ok(t) = reader.GetNativeMediaType(stream, i) else { break };
            if let Ok(s) = t.GetUINT64(&MF_MT_FRAME_SIZE) {
                if (s >> 32) * (s & 0xffff_ffff) > (size >> 32) * (size & 0xffff_ffff) {
                    size = s;
                }
            }
        }
        let (nw, nh) = (((size >> 32) as u32).max(2), (size as u32).max(2));
        let tw = tw.min(nw.max(320));
        let th = ((tw as f32 * nh as f32 / nw as f32 / 2.0).round() as u32 * 2).clamp(240, tw);
        let want = MFCreateMediaType().map_err(blocked)?;
        want.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(blocked)?;
        want.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12).map_err(blocked)?;
        want.SetUINT64(&MF_MT_FRAME_SIZE, pack(tw, th)).map_err(blocked)?;
        if reader.SetCurrentMediaType(stream, None, &want).is_err() {
            want.DeleteItem(&MF_MT_FRAME_SIZE).map_err(blocked)?;
            reader.SetCurrentMediaType(stream, None, &want).map_err(blocked)?;
        }
        let cur = reader.GetCurrentMediaType(stream).map_err(blocked)?;
        let size = cur.GetUINT64(&MF_MT_FRAME_SIZE).map_err(blocked)?;
        let (w, h) = ((size >> 32) as u32 & !1, size as u32 & !1);
        let stride = cur.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| (s as i32).unsigned_abs()).unwrap_or(w).max(w);
        Ok(Webcam { reader, _source: source, w, h, stride })
    }
}

impl Webcam {
    /// The next frame into `out`, with its time in seconds; None when there wasn't one.
    unsafe fn read(&self, out: &mut Vec<u8>) -> Result<Option<f64>, String> {
        unsafe {
            let mut flags = 0u32;
            let mut ts = 0i64;
            let mut sample: Option<IMFSample> = None;
            self.reader
                .ReadSample(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample))
                .map_err(|e| format!("The camera stopped ({e})."))?;
            if flags & (MF_SOURCE_READERF_ERROR.0 as u32 | MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                return Err("The camera stopped.".into());
            }
            let Some(sample) = sample else { return Ok(None) };
            copy_out(&sample, out).map_err(|e| e.to_string())?;
            Ok(Some(ts as f64 / 1e7))
        }
    }
}

/// A sample's bytes.
unsafe fn copy_out(sample: &IMFSample, out: &mut Vec<u8>) -> windows::core::Result<()> {
    unsafe {
        let buf = sample.ConvertToContiguousBuffer()?;
        let mut p = std::ptr::null_mut();
        let mut len = 0u32;
        buf.Lock(&mut p, None, Some(&mut len))?;
        out.clear();
        out.extend_from_slice(std::slice::from_raw_parts(p, len as usize));
        buf.Unlock()
    }
}

/// A sample holding `data`, at frame `n`.
unsafe fn sample_of(data: &[u8], n: u64) -> windows::core::Result<IMFSample> {
    unsafe {
        let buf = MFCreateMemoryBuffer(data.len() as u32)?;
        let mut p = std::ptr::null_mut();
        buf.Lock(&mut p, None, None)?;
        std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
        buf.Unlock()?;
        buf.SetCurrentLength(data.len() as u32)?;
        let s = MFCreateSample()?;
        s.AddBuffer(&buf)?;
        let dur = 10_000_000 / FPS as i64;
        s.SetSampleTime(n as i64 * dur)?;
        s.SetSampleDuration(dur)?;
        Ok(s)
    }
}

/// The first synchronous transform Windows has from `input` to `output`.
unsafe fn find_mft(category: GUID, input: GUID, output: GUID) -> windows::core::Result<IMFTransform> {
    use windows::Win32::System::Com::CoTaskMemFree;
    unsafe {
        let i = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: input };
        let o = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: output };
        let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0u32;
        MFTEnumEx(category, MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_LOCALMFT | MFT_ENUM_FLAG_SORTANDFILTER, Some(&i), Some(&o), &mut list, &mut count)?;
        if list.is_null() || count == 0 {
            return Err(windows::core::Error::from(MF_E_TOPO_CODEC_NOT_FOUND));
        }
        let all = std::slice::from_raw_parts_mut(list, count as usize);
        let mut found = None;
        for a in all.iter_mut() {
            if let Some(a) = a.take() {
                if found.is_none() {
                    found = a.ActivateObject::<IMFTransform>().ok();
                }
            }
        }
        CoTaskMemFree(Some(list as *const _));
        found.ok_or_else(|| windows::core::Error::from(MF_E_TOPO_CODEC_NOT_FOUND))
    }
}

/// A VARIANT as ICodecAPI takes it (the windows crate's needs its huge OLE module).
#[repr(C)]
struct Variant {
    vt: u16,
    reserved: [u16; 3],
    value: u64,
    more: u64,
}

/// ICodecAPI::SetValue, called through its vtable (slot 9, after IUnknown's three and
/// IsSupported, IsModifiable, GetParameterRange, GetParameterValues, GetDefaultValue, GetValue).
unsafe fn set_value(c: &ICodecAPI, what: &GUID, vt: u16, value: u64) {
    type SetValue = unsafe extern "system" fn(*mut std::ffi::c_void, *const GUID, *const Variant) -> windows::core::HRESULT;
    unsafe {
        let this = c.as_raw();
        let vtbl = *(this as *const *const usize);
        let f: SetValue = std::mem::transmute(*vtbl.add(9));
        let v = Variant { vt, reserved: [0; 3], value, more: 0 };
        let r = f(this, what, &v);
        if r.is_err() {
            log::debug!("video encoder setting {what:?}: {r:?}");
        }
    }
}

unsafe fn set_u32(c: &ICodecAPI, what: &GUID, v: u32) {
    // VT_UI4
    unsafe { set_value(c, what, 19, v as u64) }
}

unsafe fn set_bool(c: &ICodecAPI, what: &GUID, v: bool) {
    // VT_BOOL, VARIANT_TRUE is -1
    unsafe { set_value(c, what, 11, if v { 0xffff } else { 0 }) }
}

/// Takes what a transform has ready; None when it needs more input. `Err(STREAM_CHANGE)`
/// when its output format changed (the decoder found the picture's real size).
unsafe fn pull(mft: &IMFTransform) -> windows::core::Result<Option<Vec<u8>>> {
    unsafe {
        let info = mft.GetOutputStreamInfo(0)?;
        let provides = info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32 != 0;
        let sample = if provides {
            None
        } else {
            let s = MFCreateSample()?;
            s.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max(1 << 16))?)?;
            Some(s)
        };
        let mut db = [MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(sample), dwStatus: 0, pEvents: ManuallyDrop::new(None) }];
        let mut status = 0u32;
        let r = mft.ProcessOutput(0, &mut db, &mut status);
        let sample = ManuallyDrop::take(&mut db[0].pSample);
        drop(ManuallyDrop::take(&mut db[0].pEvents));
        match r {
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(None),
            Err(e) => Err(e),
            Ok(()) => {
                let mut out = vec![];
                if let Some(s) = sample {
                    copy_out(&s, &mut out)?;
                }
                Ok(Some(out))
            }
        }
    }
}

struct Encoder {
    mft: IMFTransform,
    codec: Option<ICodecAPI>,
    /// The last SPS and PPS, put in front of every keyframe (WhatsApp expects them there).
    params: Vec<u8>,
}

impl Encoder {
    unsafe fn new(w: u32, h: u32) -> windows::core::Result<Encoder> {
        unsafe {
            let mft = find_mft(MFT_CATEGORY_VIDEO_ENCODER, MFVideoFormat_NV12, MFVideoFormat_H264)?;
            // some encoders only take these before their formats are set
            let codec: Option<ICodecAPI> = mft.cast().ok();
            if let Some(c) = &codec {
                set_u32(c, &CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_CBR.0 as u32);
                set_u32(c, &CODECAPI_AVEncCommonMeanBitRate, BITRATE);
                set_u32(c, &CODECAPI_AVEncMPVGOPSize, FPS * 2);
                set_u32(c, &CODECAPI_AVEncMPVDefaultBPictureCount, 0);
                set_bool(c, &CODECAPI_AVLowLatencyMode, true);
            }
            let out = MFCreateMediaType()?;
            out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, BITRATE)?;
            out.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
            out.SetUINT64(&MF_MT_FRAME_RATE, pack(FPS, 1))?;
            out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
            out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Base.0 as u32)?;
            out.SetUINT32(&MF_MT_MAX_KEYFRAME_SPACING, FPS * 2)?;
            mft.SetOutputType(0, &out, 0)?;
            let inp = MFCreateMediaType()?;
            inp.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            inp.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            inp.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
            inp.SetUINT64(&MF_MT_FRAME_RATE, pack(FPS, 1))?;
            inp.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
            inp.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            mft.SetInputType(0, &inp, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Encoder { mft, codec, params: vec![] })
        }
    }

    /// One frame in, the access units that came out of it.
    unsafe fn encode(&mut self, nv12: &[u8], n: u64, key: bool) -> windows::core::Result<Vec<Vec<u8>>> {
        unsafe {
            if key && let Some(c) = &self.codec {
                set_u32(c, &CODECAPI_AVEncVideoForceKeyFrame, 1);
            }
            let s = sample_of(nv12, n)?;
            let mut out = vec![];
            if let Err(e) = self.mft.ProcessInput(0, &s, 0) {
                if e.code() != MF_E_NOTACCEPTING {
                    return Err(e);
                }
                while let Some(au) = pull(&self.mft)? {
                    out.push(self.with_params(au));
                }
                self.mft.ProcessInput(0, &s, 0)?;
            }
            while let Some(au) = pull(&self.mft)? {
                if !au.is_empty() {
                    out.push(self.with_params(au));
                }
            }
            Ok(out)
        }
    }

    fn with_params(&mut self, au: Vec<u8>) -> Vec<u8> {
        let nals = nal_units(&au);
        let has = |t: u8| nals.iter().any(|n| n.first().is_some_and(|b| b & 0x1f == t));
        if has(7) && has(8) {
            self.params.clear();
            for n in nals.iter().filter(|n| n.first().is_some_and(|b| matches!(b & 0x1f, 7 | 8))) {
                self.params.extend_from_slice(&[0, 0, 0, 1]);
                self.params.extend_from_slice(n);
            }
            return au;
        }
        if has(5) && !self.params.is_empty() {
            let mut v = self.params.clone();
            v.extend_from_slice(&au);
            return v;
        }
        au
    }
}

/// The NAL units of an Annex-B access unit, without their start codes.
fn nal_units(au: &[u8]) -> Vec<&[u8]> {
    let mut starts = vec![];
    let mut i = 0;
    while i + 3 <= au.len() {
        if au[i] == 0 && au[i + 1] == 0 && au[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = vec![];
    for (k, &s) in starts.iter().enumerate() {
        let mut e = starts.get(k + 1).map_or(au.len(), |&n| n - 3);
        // a four-byte start code's leading zero belongs to it, not to this unit
        while e > s && au[e - 1] == 0 && k + 1 < starts.len() {
            e -= 1;
        }
        if e > s {
            out.push(&au[s..e]);
        }
    }
    out
}

// ------------------------------------------------------------------ their picture

struct Decoder {
    mft: IMFTransform,
    /// Size of the decoded frames (rows may be padded), what to show of them, row stride.
    w: u32,
    h: u32,
    show: (u32, u32),
    stride: u32,
}

impl Decoder {
    unsafe fn new() -> windows::core::Result<Decoder> {
        unsafe {
            let mft = find_mft(MFT_CATEGORY_VIDEO_DECODER, MFVideoFormat_H264, MFVideoFormat_NV12)?;
            if let Ok(a) = mft.GetAttributes() {
                // every frame out as soon as it's in, no reordering delay
                let _ = a.SetUINT32(&MF_LOW_LATENCY, 1);
            }
            let inp = MFCreateMediaType()?;
            inp.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            inp.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            inp.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            mft.SetInputType(0, &inp, 0)?;
            let mut d = Decoder { mft, w: 0, h: 0, show: (0, 0), stride: 0 };
            d.pick_output()?;
            d.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            d.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(d)
        }
    }

    unsafe fn pick_output(&mut self) -> windows::core::Result<()> {
        unsafe {
            let mut k = 0;
            loop {
                let t = self.mft.GetOutputAvailableType(0, k)?;
                if t.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_NV12 {
                    self.mft.SetOutputType(0, &t, 0)?;
                    let size = t.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
                    self.w = (size >> 32) as u32;
                    self.h = size as u32;
                    self.stride = t.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| (s as i32).unsigned_abs()).unwrap_or(self.w).max(self.w);
                    self.show = (self.w, self.h);
                    let mut area = [0u8; 16];
                    if t.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut area, None).is_ok() {
                        let cx = u32::from_le_bytes(area[8..12].try_into().unwrap_or_default());
                        let cy = u32::from_le_bytes(area[12..16].try_into().unwrap_or_default());
                        if cx > 0 && cy > 0 && cx <= self.w && cy <= self.h {
                            self.show = (cx, cy);
                        }
                    }
                    return Ok(());
                }
                k += 1;
            }
        }
    }

    /// One access unit in, the frames that came out (NV12).
    unsafe fn decode(&mut self, au: &[u8], n: u64) -> windows::core::Result<Vec<Vec<u8>>> {
        unsafe {
            let s = sample_of(au, n)?;
            let mut out = vec![];
            let mut fed = self.mft.ProcessInput(0, &s, 0).is_ok();
            for _ in 0..8 {
                match pull(&self.mft) {
                    Ok(Some(f)) => out.push(f),
                    Ok(None) if fed => break,
                    Ok(None) => {
                        self.mft.ProcessInput(0, &s, 0)?;
                        fed = true;
                    }
                    Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => self.pick_output()?,
                    Err(e) => return Err(e),
                }
            }
            Ok(out)
        }
    }
}

/// The other person's video, decoded as it comes. Stops when dropped (or the call ends).
pub struct PeerVideo {
    rx: async_channel::Receiver<VideoFrame>,
    pub picture: Shared,
}

impl Drop for PeerVideo {
    fn drop(&mut self) {
        self.rx.close();
    }
}

impl PeerVideo {
    /// Starts the decoder; the sender is the call's video sink.
    pub fn start(wake: Wake) -> Result<(PeerVideo, async_channel::Sender<VideoFrame>), String> {
        let (tx, rx) = async_channel::bounded::<VideoFrame>(16);
        let picture: Shared = Arc::default();
        let (r, p) = (rx.clone(), picture.clone());
        mf_thread("peer-video", move || {
            let mut dec = match unsafe { Decoder::new() } {
                Ok(d) => d,
                Err(e) => {
                    log::warn!("video: no H.264 decoder: {e}");
                    return;
                }
            };
            let mut waiting = true;
            let mut n = 0u64;
            while let Ok(f) = r.recv_blocking() {
                if waiting && !f.keyframe {
                    PEER_KEYFRAME.store(true, Ordering::Relaxed);
                    continue;
                }
                n += 1;
                match unsafe { dec.decode(&f.data, n) } {
                    Ok(frames) => {
                        waiting = false;
                        if let Some(nv) = frames.last() {
                            let img = nv12_view(nv, &dec, f.orientation);
                            put(&p, img, &wake);
                        }
                    }
                    Err(e) => {
                        log::warn!("video: decoding: {e}");
                        waiting = true;
                        PEER_KEYFRAME.store(true, Ordering::Relaxed);
                    }
                }
            }
        })
        .map_err(|e| e.to_string())?;
        Ok((PeerVideo { rx, picture }, tx))
    }
}

fn nv12_view(nv: &[u8], d: &Decoder, orientation: u8) -> ColorImage {
    let (sw, sh) = d.show;
    // the planes are laid out at the full (padded) height
    let need = d.stride as usize * d.h as usize * 3 / 2;
    if nv.len() < need || sw == 0 || sh == 0 {
        return ColorImage::new([1, 1], vec![Color32::BLACK]);
    }
    let y = &nv[..d.stride as usize * d.h as usize];
    let uv = &nv[d.stride as usize * d.h as usize..];
    yuv_image(y, uv, sw, sh, d.stride, orientation & 3, false)
}

/// NV12 to a picture: turned clockwise `quarter` times, and mirrored for your own preview.
fn nv12_to_image(nv: &[u8], w: u32, h: u32, stride: u32, quarter: u8, mirror: bool) -> ColorImage {
    let split = stride as usize * h as usize;
    if nv.len() < split * 3 / 2 {
        return ColorImage::new([1, 1], vec![Color32::BLACK]);
    }
    yuv_image(&nv[..split], &nv[split..], w, h, stride, quarter, mirror)
}

fn yuv_image(yp: &[u8], uv: &[u8], w: u32, h: u32, stride: u32, quarter: u8, mirror: bool) -> ColorImage {
    let (w, h, s) = (w as usize, h as usize, stride as usize);
    let px = |x: usize, y: usize| -> Color32 {
        let l = yp[y * s + x] as f32 - 16.0;
        let i = (y / 2) * s + (x & !1);
        let (u, v) = (uv[i] as f32 - 128.0, uv[i + 1] as f32 - 128.0);
        // BT.601, studio range
        let c = 1.164 * l;
        let r = c + 1.596 * v;
        let g = c - 0.392 * u - 0.813 * v;
        let b = c + 2.017 * u;
        Color32::from_rgb(r.clamp(0.0, 255.0) as u8, g.clamp(0.0, 255.0) as u8, b.clamp(0.0, 255.0) as u8)
    };
    let (ow, oh) = if quarter % 2 == 1 { (h, w) } else { (w, h) };
    let mut out = Vec::with_capacity(ow * oh);
    for oy in 0..oh {
        for ox in 0..ow {
            let ox = if mirror { ow - 1 - ox } else { ox };
            let (x, y) = match quarter {
                1 => (oy, h - 1 - ox),
                2 => (w - 1 - ox, h - 1 - oy),
                3 => (w - 1 - oy, ox),
                _ => (ox, oy),
            };
            out.push(px(x, y));
        }
    }
    ColorImage::new([ow, oh], out)
}

/// For the demo: the test camera through the real encoder and decoder, shown as the other
/// person's video, so the whole picture path can be seen working without a call.
pub fn loopback(wake: Wake) -> Result<(Camera, PeerVideo), String> {
    let (cam, rx) = Camera::open(wake.clone())?;
    let (peer, tx) = PeerVideo::start(wake)?;
    std::thread::spawn(move || {
        let mut n = 0u32;
        while let Ok(au) = rx.recv_blocking() {
            n += 1;
            let keyframe = nal_units(&au).iter().any(|n| n.first().is_some_and(|b| matches!(b & 0x1f, 5 | 7)));
            let f = VideoFrame::builder().data(au).keyframe(keyframe).orientation(0).timestamp(n * 6000).generation(0).build();
            if tx.send_blocking(f).is_err() {
                break;
            }
        }
    });
    Ok((cam, peer))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nal_units_split_on_start_codes() {
        let au = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 9, 9];
        let n = nal_units(&au);
        assert_eq!(n, vec![&[0x67, 1, 2][..], &[0x68, 3][..], &[0x65, 9, 9][..]]);
    }

    #[test]
    fn quarter_turns_swap_the_sides() {
        let (w, h) = (4u32, 2u32);
        let nv = vec![128u8; (w * h * 3 / 2) as usize];
        assert_eq!(nv12_to_image(&nv, w, h, w, 1, false).size(), [2, 4]);
        assert_eq!(nv12_to_image(&nv, w, h, w, 2, true).size(), [4, 2]);
    }

    /// The test picture through Windows' encoder and decoder and back.
    #[test]
    #[ignore = "needs Media Foundation's H.264 codecs"]
    fn h264_round_trip() {
        unsafe {
            use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_LITE).unwrap();
            let mut enc = Encoder::new(640, 480).unwrap();
            let mut dec = Decoder::new().unwrap();
            let mut pic = vec![];
            let mut got = 0;
            for n in 0..20 {
                test_picture(&mut pic, 640, 480, n);
                // low latency: every frame comes straight back out
                let aus = enc.encode(&pic, n, n == 0).unwrap();
                assert_eq!(aus.len(), 1, "frame {n} held back");
                for au in aus {
                    got += dec.decode(&au, n).unwrap().len();
                }
            }
            assert_eq!(got, 20, "{got} frames decoded");
            assert_eq!(dec.show, (640, 480));
        }
    }
}
