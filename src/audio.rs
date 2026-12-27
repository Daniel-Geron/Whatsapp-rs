//! Voice messages: recording from the microphone, encoding to Opus in Ogg (what WhatsApp's
//! phones send), and playing voice and audio messages inside the app.
//!
//! Everything is pure Rust over WASAPI (cpal): `rusty-opus` encodes and decodes Opus, the
//! `ogg` crate reads and writes the container, and Symphonia decodes MP3 / AAC (M4A) audio.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Opus works at 48 kHz.
const RATE: u32 = 48_000;
/// 20 ms frames.
const FRAME: usize = 960;
/// Samples the encoder delays its output by; players skip them (RFC 7845 §4.2).
const PRE_SKIP: u16 = 312;
/// Bars in a voice message's waveform, as WhatsApp sends it.
pub const WAVE_BARS: usize = 64;

/// Decoded audio, interleaved.
#[derive(Clone)]
pub struct Pcm {
    pub samples: Arc<Vec<f32>>,
    pub channels: usize,
    pub rate: u32,
}

impl Pcm {
    pub fn seconds(&self) -> f32 {
        self.samples.len() as f32 / (self.channels.max(1) as f32 * self.rate.max(1) as f32)
    }

    /// Loudness in `bars` buckets, 0-100.
    pub fn waveform(&self, bars: usize) -> Vec<u8> {
        let frames = self.samples.len() / self.channels.max(1);
        waveform_of(frames, bars, |f| {
            let c = self.channels.max(1);
            (0..c).map(|k| self.samples[f * c + k].abs()).fold(0.0, f32::max)
        })
    }
}

fn waveform_of(frames: usize, bars: usize, amp: impl Fn(usize) -> f32) -> Vec<u8> {
    if frames == 0 || bars == 0 {
        return vec![0; bars];
    }
    let per = (frames / bars).max(1);
    let raw: Vec<f32> = (0..bars)
        .map(|b| {
            let (s, e) = (b * per, ((b + 1) * per).min(frames));
            if s >= e {
                return 0.0;
            }
            // RMS of the bucket, sampled sparsely: plenty for a picture
            let step = ((e - s) / 200).max(1);
            let (mut sum, mut n) = (0.0f32, 0);
            let mut f = s;
            while f < e {
                let a = amp(f);
                sum += a * a;
                n += 1;
                f += step;
            }
            (sum / n.max(1) as f32).sqrt()
        })
        .collect();
    let peak = raw.iter().cloned().fold(0.0f32, f32::max).max(1e-4);
    raw.iter().map(|v| ((v / peak).sqrt() * 100.0).round().clamp(0.0, 100.0) as u8).collect()
}

// ------------------------------------------------------------------ recording

/// A recording in progress. Dropping it stops the microphone.
pub struct Recorder {
    stop: Arc<AtomicBool>,
    samples: Arc<Mutex<Vec<f32>>>,
    rate: u32,
    /// Recent loudness (f32 bits), for the level meter.
    level: Arc<AtomicU32>,
    pub started: Instant,
}

/// A finished recording, ready to send.
pub struct Voice {
    pub ogg: Vec<u8>,
    pub seconds: u32,
    pub waveform: Vec<u8>,
}

impl Recorder {
    /// Opens the default microphone. Fails right away when there is none.
    pub fn start() -> Result<Recorder, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let samples = Arc::new(Mutex::new(Vec::with_capacity(RATE as usize * 60)));
        let level = Arc::new(AtomicU32::new(0));
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<u32, String>>();
        let (s2, smp, lv) = (stop.clone(), samples.clone(), level.clone());
        // a cpal stream must stay on the thread that made it
        std::thread::Builder::new()
            .name("mic".into())
            .spawn(move || {
                let stream = match open_input(smp, lv) {
                    Ok((stream, rate)) => {
                        let _ = ready_tx.send(Ok(rate));
                        stream
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                while !s2.load(Ordering::Relaxed) {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                drop(stream);
            })
            .map_err(|e| e.to_string())?;
        let rate = ready_rx.recv_timeout(std::time::Duration::from_secs(5)).map_err(|_| "The microphone didn't answer.".to_string())??;
        Ok(Recorder { stop, samples, rate, level, started: Instant::now() })
    }

    pub fn seconds(&self) -> f32 {
        self.samples.lock().map(|s| s.len() as f32 / self.rate as f32).unwrap_or(0.0)
    }

    /// Loudness right now, 0-1.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed)).clamp(0.0, 1.0)
    }

    /// Stops and encodes. `None` for a recording too short to send.
    pub fn finish(self) -> Option<Voice> {
        self.stop.store(true, Ordering::Relaxed);
        let mono = std::mem::take(&mut *self.samples.lock().ok()?);
        if mono.len() < self.rate as usize / 2 {
            return None;
        }
        let pcm = resample(&mono, 1, self.rate, RATE);
        let seconds = (pcm.len() as f32 / RATE as f32).round().max(1.0) as u32;
        let waveform = waveform_of(pcm.len(), WAVE_BARS, |f| pcm[f].abs());
        let ogg = encode_ogg_opus(&pcm).ok()?;
        Some(Voice { ogg, seconds, waveform })
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn open_input(out: Arc<Mutex<Vec<f32>>>, level: Arc<AtomicU32>) -> Result<(cpal::Stream, u32), String> {
    if crate::sys::headless() {
        return Err("No microphone found.".into());
    }
    let device = cpal::default_host().default_input_device().ok_or("No microphone found.")?;
    let config = device.default_input_config().map_err(|e| format!("Can't use the microphone: {e}"))?;
    let channels = config.channels() as usize;
    let rate = config.sample_rate();
    fn build<T: SizedSample>(device: &cpal::Device, config: cpal::StreamConfig, channels: usize, out: Arc<Mutex<Vec<f32>>>, level: Arc<AtomicU32>) -> Result<cpal::Stream, String>
    where
        f32: FromSample<T>,
    {
        let data = move |data: &[T], _: &_| {
            let mut peak = 0.0f32;
            if let Ok(mut v) = out.lock() {
                for frame in data.chunks(channels.max(1)) {
                    let s = frame.iter().map(|&x| x.to_sample::<f32>()).sum::<f32>() / frame.len() as f32;
                    peak = peak.max(s.abs());
                    v.push(s);
                }
            }
            // a meter that falls back slowly
            let old = f32::from_bits(level.load(Ordering::Relaxed));
            let lv = (peak * 3.0).min(1.0).max(old * 0.85);
            level.store(lv.to_bits(), Ordering::Relaxed);
        };
        let err = |e: cpal::Error| log::warn!("microphone: {e}");
        device.build_input_stream(config, data, err, None).map_err(|e| format!("Can't record: {e}"))
    }
    let c = config.config();
    let stream = match config.sample_format() {
        SampleFormat::F32 => build::<f32>(&device, c, channels, out, level),
        SampleFormat::I16 => build::<i16>(&device, c, channels, out, level),
        SampleFormat::I32 => build::<i32>(&device, c, channels, out, level),
        SampleFormat::U16 => build::<u16>(&device, c, channels, out, level),
        f => Err(format!("The microphone's format ({f}) isn't supported.")),
    }?;
    stream.play().map_err(|e| format!("Can't start the microphone: {e}"))?;
    Ok((stream, rate))
}

/// Linear-interpolation resampling of interleaved audio. Good enough for speech and for
/// playback through a device at another rate.
fn resample(input: &[f32], channels: usize, from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    let ch = channels.max(1);
    let frames = input.len() / ch;
    let out_frames = (frames as u64 * to as u64 / from as u64) as usize;
    let step = from as f64 / to as f64;
    let mut out = Vec::with_capacity(out_frames * ch);
    for i in 0..out_frames {
        let pos = i as f64 * step;
        let a = pos as usize;
        let t = (pos - a as f64) as f32;
        let b = (a + 1).min(frames - 1);
        for c in 0..ch {
            out.push(input[a * ch + c] * (1.0 - t) + input[b * ch + c] * t);
        }
    }
    out
}

/// Mono 48 kHz samples as an Ogg Opus file, like WhatsApp's voice notes.
pub fn encode_ogg_opus(pcm: &[f32]) -> Result<Vec<u8>, String> {
    use ogg::writing::{PacketWriteEndInfo as End, PacketWriter};
    let mut enc = rusty_opus::OpusEncoder::new(RATE as i32, 1, rusty_opus::Application::Voip).map_err(|e| format!("{e:?}"))?;
    enc.bitrate_bps = 32_000;
    let serial: u32 = rand_serial();
    let mut w = PacketWriter::new(Vec::new());
    let mut head = b"OpusHead".to_vec();
    head.push(1); // version
    head.push(1); // channels
    head.extend_from_slice(&PRE_SKIP.to_le_bytes());
    head.extend_from_slice(&RATE.to_le_bytes());
    head.extend_from_slice(&0i16.to_le_bytes()); // gain
    head.push(0); // mapping family
    w.write_packet(head, serial, End::EndPage, 0).map_err(|e| e.to_string())?;
    let vendor = b"whatsapp-rs";
    let mut tags = b"OpusTags".to_vec();
    tags.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    tags.extend_from_slice(vendor);
    tags.extend_from_slice(&0u32.to_le_bytes());
    w.write_packet(tags, serial, End::EndPage, 0).map_err(|e| e.to_string())?;

    let frames = pcm.len().div_ceil(FRAME).max(1);
    let mut buf = [0u8; 1500];
    let mut frame = vec![0.0f32; FRAME];
    for i in 0..frames {
        let s = i * FRAME;
        let e = (s + FRAME).min(pcm.len());
        frame.fill(0.0);
        frame[..e - s].copy_from_slice(&pcm[s..e]);
        let n = enc.encode(&frame, FRAME, &mut buf).map_err(|e| format!("{e:?}"))?;
        let last = i + 1 == frames;
        let gp = if last { pcm.len() as u64 + PRE_SKIP as u64 } else { (s + FRAME) as u64 + PRE_SKIP as u64 };
        // a page about every second
        let end = if last { End::EndStream } else if i % 50 == 49 { End::EndPage } else { End::NormalPacket };
        w.write_packet(buf[..n].to_vec(), serial, end, gp).map_err(|e| e.to_string())?;
    }
    Ok(w.into_inner())
}

fn rand_serial() -> u32 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(1);
    (t as u32) ^ ((t >> 32) as u32) ^ std::process::id()
}

// ------------------------------------------------------------------ decoding

/// Decodes a voice or audio message: Opus in Ogg, MP3, or AAC in MP4.
pub fn decode(bytes: &[u8]) -> Result<Pcm, String> {
    // Ogg holds Opus (voice messages) or Vorbis (some music files)
    if bytes.starts_with(b"OggS") {
        if let Ok(p) = decode_ogg_opus(bytes) {
            return Ok(p);
        }
    }
    decode_symphonia(bytes)
}

fn decode_ogg_opus(bytes: &[u8]) -> Result<Pcm, String> {
    let mut r = ogg::reading::PacketReader::new(std::io::Cursor::new(bytes));
    let head = r.read_packet().map_err(|e| e.to_string())?.ok_or("empty file")?;
    if !head.data.starts_with(b"OpusHead") {
        return Err("not an Opus file".into());
    }
    let channels = head.data.get(9).copied().unwrap_or(1).clamp(1, 2) as usize;
    let pre_skip = head.data.get(10..12).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let mut dec = rusty_opus::OpusDecoder::new(RATE as i32, channels).map_err(|e| format!("{e:?}"))?;
    let mut out: Vec<f32> = Vec::new();
    let mut buf = vec![0.0f32; 5760 * channels];
    let mut first = true;
    while let Some(p) = r.read_packet().map_err(|e| e.to_string())? {
        if first {
            first = false;
            if p.data.starts_with(b"OpusTags") {
                continue;
            }
        }
        match dec.decode(&p.data, 5760, &mut buf) {
            Ok(n) => out.extend_from_slice(&buf[..n * channels]),
            Err(e) => log::warn!("opus packet: {e:?}"),
        }
    }
    let skip = (pre_skip * channels).min(out.len());
    out.drain(..skip);
    Ok(Pcm { samples: Arc::new(out), channels, rate: RATE })
}

fn decode_symphonia(bytes: &[u8]) -> Result<Pcm, String> {
    use symphonia::core::audio::SampleBuffer;
    use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
    use symphonia::core::errors::Error as SErr;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;

    let mss = MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes.to_vec())), Default::default());
    let probed = symphonia::default::get_probe()
        .format(&Hint::new(), mss, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|e| format!("unsupported audio: {e}"))?;
    let mut format = probed.format;
    let track = format.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL).ok_or("no audio track")?;
    let track_id = track.id;
    let mut dec = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default()).map_err(|e| format!("unsupported audio: {e}"))?;
    let mut out = Vec::new();
    let (mut channels, mut rate) = (track.codec_params.channels.map_or(0, |c| c.count()), track.codec_params.sample_rate.unwrap_or(0));
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SErr::IoError(_)) => break,
            Err(SErr::ResetRequired) => break,
            Err(e) => return Err(e.to_string()),
        };
        if packet.track_id() != track_id {
            continue;
        }
        match dec.decode(&packet) {
            Ok(buf) => {
                let spec = *buf.spec();
                channels = spec.channels.count();
                rate = spec.rate;
                let mut sb = SampleBuffer::<f32>::new(buf.capacity() as u64, spec);
                sb.copy_interleaved_ref(buf);
                out.extend_from_slice(sb.samples());
            }
            Err(SErr::DecodeError(_)) => continue,
            Err(e) => return Err(e.to_string()),
        }
        // an hour of stereo is plenty for a chat app
        if out.len() > 48_000 * 2 * 3600 {
            break;
        }
    }
    if channels == 0 || rate == 0 {
        return Err("no audio in this file".into());
    }
    Ok(Pcm { samples: Arc::new(out), channels, rate })
}

// ------------------------------------------------------------------ playback

/// Plays one message's audio. Dropping it stops the sound.
pub struct Player {
    pub chat: String,
    pub id: String,
    pcm: Pcm,
    /// Position in source frames (f64 bits).
    pos: Arc<AtomicU64>,
    paused: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    /// Playback speed (f32 bits): 1, 1.5 or 2.
    speed: Arc<AtomicU32>,
}

impl Player {
    pub fn start(chat: String, id: String, pcm: Pcm, speed: f32) -> Result<Player, String> {
        let pos = Arc::new(AtomicU64::new(0f64.to_bits()));
        let paused = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let spd = Arc::new(AtomicU32::new(speed.to_bits()));
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let shared = (pcm.clone(), pos.clone(), paused.clone(), done.clone(), stop.clone(), spd.clone());
        std::thread::Builder::new()
            .name("player".into())
            .spawn(move || {
                let (pcm, pos, paused, done, stop, spd) = shared;
                if crate::sys::headless() {
                    // window-less tests never open the speakers: a clock moves the position
                    let _ = ready_tx.send(Ok(()));
                    let frames = (pcm.samples.len() / pcm.channels.max(1)) as f64;
                    while !stop.load(Ordering::Relaxed) && !done.load(Ordering::Relaxed) {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                        if !paused.load(Ordering::Relaxed) {
                            let p = f64::from_bits(pos.load(Ordering::Relaxed)) + pcm.rate as f64 * 0.02 * f32::from_bits(spd.load(Ordering::Relaxed)) as f64;
                            pos.store(p.min(frames).to_bits(), Ordering::Relaxed);
                            if p + 1.0 >= frames {
                                done.store(true, Ordering::Relaxed);
                            }
                        }
                    }
                    return;
                }
                let stream = match open_output(pcm, pos, paused, done.clone(), spd) {
                    Ok(s) => {
                        let _ = ready_tx.send(Ok(()));
                        s
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                while !stop.load(Ordering::Relaxed) && !done.load(Ordering::Relaxed) {
                    std::thread::sleep(std::time::Duration::from_millis(30));
                }
                // let the last buffer play out
                std::thread::sleep(std::time::Duration::from_millis(120));
                drop(stream);
            })
            .map_err(|e| e.to_string())?;
        ready_rx.recv_timeout(std::time::Duration::from_secs(5)).map_err(|_| "The speakers didn't answer.".to_string())??;
        Ok(Player { chat, id, pcm, pos, paused, done, stop, speed: spd })
    }

    pub fn is(&self, chat: &str, id: &str) -> bool {
        self.chat == chat && self.id == id
    }

    pub fn duration(&self) -> f32 {
        self.pcm.seconds()
    }

    pub fn position(&self) -> f32 {
        f64::from_bits(self.pos.load(Ordering::Relaxed)) as f32 / self.pcm.rate as f32
    }

    pub fn waveform(&self, bars: usize) -> Vec<u8> {
        self.pcm.waveform(bars)
    }

    pub fn paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    pub fn finished(&self) -> bool {
        self.done.load(Ordering::Relaxed)
    }

    pub fn toggle(&self) {
        self.paused.fetch_xor(true, Ordering::Relaxed);
    }

    /// Jumps to a fraction (0-1) of the message.
    pub fn seek(&self, frac: f32) {
        let frames = (self.pcm.samples.len() / self.pcm.channels.max(1)) as f64;
        self.pos.store((frac.clamp(0.0, 1.0) as f64 * frames).to_bits(), Ordering::Relaxed);
    }

    pub fn speed(&self) -> f32 {
        f32::from_bits(self.speed.load(Ordering::Relaxed))
    }

    pub fn set_speed(&self, s: f32) {
        self.speed.store(s.to_bits(), Ordering::Relaxed);
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Volume of voice messages, audio and videos played in the app, 0–1 (as f32 bits). Not used
/// for notification sounds. Read by the speakers' callback, so a change is heard right away.
static MEDIA_VOLUME: AtomicU32 = AtomicU32::new(0x3f80_0000); // 1.0

pub fn set_media_volume(v: f32) {
    MEDIA_VOLUME.store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
}

/// The slider's 0–1 as a loudness factor: squared, so the middle sounds about half as loud.
fn media_gain() -> f32 {
    let v = f32::from_bits(MEDIA_VOLUME.load(Ordering::Relaxed));
    v * v
}

/// Plays a sound faster without raising its pitch (WSOLA): the output is made of short slices
/// of the original at its own speed, each fading into the next. The next slice is taken from
/// about where playback should be by then, moved a little so its waves line up with the ones
/// playing. At 1x the slices join seamlessly, so the output is the original.
struct Stretch {
    /// The slice fading out and the one fading in, as positions in source frames.
    from: f64,
    to: f64,
    /// How far into the fade, in source frames.
    at: f64,
    /// Length of a fade (20 ms) and how far a slice may be moved (10 ms), in source frames.
    hop: usize,
    reach: usize,
}

impl Stretch {
    fn new(pcm: &Pcm, pos: f64) -> Stretch {
        let hop = (pcm.rate as usize / 50).max(8);
        Stretch { from: pos, to: pos, at: 0.0, hop, reach: hop / 2 }
    }

    /// Playback jumped (the waveform was clicked): fade over to there.
    fn jump(&mut self, pos: f64) {
        self.from = self.to + self.at;
        self.to = pos;
        self.at = 0.0;
    }

    /// One channel's sample at the current point.
    fn sample(&self, pcm: &Pcm, ch: usize) -> f32 {
        let a = lerp_at(pcm, self.from + self.at, ch);
        if self.from == self.to {
            return a;
        }
        let k = 0.5 - 0.5 * (std::f32::consts::PI * (self.at / self.hop as f64) as f32).cos();
        a + (lerp_at(pcm, self.to + self.at, ch) - a) * k
    }

    /// Moves on by `step` source frames; `pos` is where playback should be by then.
    fn advance(&mut self, pcm: &Pcm, step: f64, pos: f64) {
        self.at += step;
        if self.at >= self.hop as f64 {
            self.at -= self.hop as f64;
            // what would come next if nothing were skipped
            self.from = self.to + self.hop as f64;
            self.to = if (self.from + self.at - pos).abs() <= self.reach as f64 { self.from } else { self.best_match(pcm, pos - self.at) };
        }
    }

    /// The place near `want` that looks most like what follows at `self.from`.
    fn best_match(&self, pcm: &Pcm, want: f64) -> f64 {
        let ch = pcm.channels.max(1);
        let frames = pcm.samples.len() / ch;
        let from = self.from.max(0.0) as usize;
        let want = want.max(0.0) as usize;
        if from + self.hop >= frames || want + self.reach + self.hop >= frames {
            return want as f64;
        }
        let mono = |i: usize| if ch == 1 { pcm.samples[i] } else { pcm.samples[i * ch] + pcm.samples[i * ch + 1] };
        let score = |start: usize, skip: usize| {
            let (mut dot, mut energy) = (0.0f32, 1e-6f32);
            for i in (0..self.hop).step_by(skip) {
                let v = mono(start + i);
                dot += mono(from + i) * v;
                energy += v * v;
            }
            dot / energy.sqrt()
        };
        let best = |lo: usize, hi: usize, by: usize, skip: usize| {
            let mut top = (want.clamp(lo, hi), f32::MIN);
            for c in (lo..=hi).step_by(by) {
                let v = score(c, skip);
                if v > top.1 {
                    top = (c, v);
                }
            }
            top.0
        };
        // roughly first, then exactly around the best place
        let (lo, hi) = (want.saturating_sub(self.reach), want + self.reach);
        let c = best(lo, hi, 4, 4);
        // the fraction keeps both slices on the same grid, so neither sounds duller
        best(c.saturating_sub(3).max(lo), (c + 3).min(hi), 1, 1) as f64 + self.from.fract()
    }
}

/// The sound at a position between two frames; silence outside it.
fn lerp_at(pcm: &Pcm, p: f64, ch: usize) -> f32 {
    let n = pcm.channels.max(1);
    let i = p.max(0.0) as usize;
    if (i + 2) * n > pcm.samples.len() {
        return 0.0;
    }
    let t = (p - i as f64) as f32;
    pcm.samples[i * n + ch] * (1.0 - t) + pcm.samples[(i + 1) * n + ch] * t
}

fn open_output(pcm: Pcm, pos: Arc<AtomicU64>, paused: Arc<AtomicBool>, done: Arc<AtomicBool>, speed: Arc<AtomicU32>) -> Result<cpal::Stream, String> {
    let device = cpal::default_host().default_output_device().ok_or("No speakers found.")?;
    let config = device.default_output_config().map_err(|e| format!("Can't play audio: {e}"))?;
    let out_ch = config.channels() as usize;
    let out_rate = config.sample_rate() as f64;
    fn build<T: SizedSample + FromSample<f32>>(
        device: &cpal::Device,
        config: cpal::StreamConfig,
        out_ch: usize,
        out_rate: f64,
        pcm: Pcm,
        pos: Arc<AtomicU64>,
        paused: Arc<AtomicBool>,
        done: Arc<AtomicBool>,
        speed: Arc<AtomicU32>,
    ) -> Result<cpal::Stream, String> {
        let src_ch = pcm.channels.max(1);
        let frames = pcm.samples.len() / src_ch;
        // automated tests play silently
        let mute = std::env::var_os("WRS_MUTE").is_some();
        // eases toward the set volume over a few ms, so moving the slider doesn't click
        let mut gain = media_gain();
        let mut last = f64::from_bits(pos.load(Ordering::Relaxed));
        let mut stretch = Stretch::new(&pcm, last);
        let data = move |out: &mut [T], _: &_| {
            let target = if mute { 0.0 } else { media_gain() };
            let silent = paused.load(Ordering::Relaxed) || done.load(Ordering::Relaxed);
            let step = pcm.rate as f64 / out_rate;
            let faster = f32::from_bits(speed.load(Ordering::Relaxed)) as f64;
            let start = pos.load(Ordering::Relaxed);
            let mut p = f64::from_bits(start);
            if p != last {
                stretch.jump(p);
                last = p;
            }
            for frame in out.chunks_mut(out_ch.max(1)) {
                if silent || p as usize + 1 >= frames {
                    frame.iter_mut().for_each(|s| *s = T::from_sample(0.0));
                    continue;
                }
                for (c, s) in frame.iter_mut().enumerate() {
                    let sc = if src_ch == 1 { 0 } else { c.min(src_ch - 1) };
                    let v = if src_ch > 1 && c >= src_ch { 0.0 } else { stretch.sample(&pcm, sc) };
                    *s = T::from_sample(v * gain);
                }
                gain += (target - gain) * 0.002;
                p += step * faster;
                stretch.advance(&pcm, step, p);
            }
            if !silent {
                if p as usize + 1 >= frames {
                    done.store(true, Ordering::Relaxed);
                }
                // a jump made meanwhile wins
                if pos.compare_exchange(start, p.to_bits(), Ordering::Relaxed, Ordering::Relaxed).is_ok() {
                    last = p;
                }
            }
        };
        let err = |e: cpal::Error| log::warn!("speakers: {e}");
        device.build_output_stream(config, data, err, None).map_err(|e| format!("Can't play audio: {e}"))
    }
    let c = config.config();
    let stream = match config.sample_format() {
        SampleFormat::F32 => build::<f32>(&device, c, out_ch, out_rate, pcm, pos, paused, done, speed),
        SampleFormat::I16 => build::<i16>(&device, c, out_ch, out_rate, pcm, pos, paused, done, speed),
        SampleFormat::I32 => build::<i32>(&device, c, out_ch, out_rate, pcm, pos, paused, done, speed),
        SampleFormat::U16 => build::<u16>(&device, c, out_ch, out_rate, pcm, pos, paused, done, speed),
        f => Err(format!("The speakers' format ({f}) isn't supported.")),
    }?;
    stream.play().map_err(|e| format!("Can't play audio: {e}"))?;
    Ok(stream)
}

/// The same sound in one channel: half the memory, for a long video's soundtrack.
pub fn mono(p: Pcm) -> Pcm {
    if p.channels <= 1 {
        return p;
    }
    let c = p.channels;
    let samples: Vec<f32> = p.samples.chunks_exact(c).map(|f| f.iter().sum::<f32>() / c as f32).collect();
    Pcm { samples: Arc::new(samples), channels: 1, rate: p.rate }
}

/// Where a message's audio is kept once downloaded, so it plays again without the network.
pub fn cache_path(id: &str) -> std::path::PathBuf {
    let d = crate::store::data_dir().join("audio");
    let _ = std::fs::create_dir_all(&d);
    let safe: String = id.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    d.join(format!("{safe}.bin"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opus_round_trip() {
        // one second of a 440 Hz tone
        let pcm: Vec<f32> = (0..RATE as usize).map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / RATE as f32).sin() * 0.5).collect();
        let ogg = encode_ogg_opus(&pcm).unwrap();
        assert!(ogg.starts_with(b"OggS"));
        let back = decode(&ogg).unwrap();
        assert_eq!(back.channels, 1);
        assert_eq!(back.rate, RATE);
        // whole frames, minus the pre-skip
        assert!((back.seconds() - 1.0).abs() < 0.05, "{}", back.seconds());
        // it's the tone, not silence
        let rms = (back.samples.iter().map(|s| s * s).sum::<f32>() / back.samples.len() as f32).sqrt();
        assert!(rms > 0.2, "{rms}");
    }

    /// Everything `pcm` sounds like at a speed, through speakers running at `out_rate`.
    fn played(pcm: &Pcm, speed: f64, out_rate: f64) -> Vec<f32> {
        let frames = pcm.samples.len() / pcm.channels;
        let (mut s, mut p, mut out) = (Stretch::new(pcm, 0.0), 0.0, Vec::new());
        let step = pcm.rate as f64 / out_rate;
        while p as usize + 1 < frames {
            out.push(s.sample(pcm, 0));
            p += step * speed;
            s.advance(pcm, step, p);
        }
        out
    }

    #[test]
    fn faster_is_not_higher() {
        // a voice-like sound: 130 Hz with overtones
        let wave = |i: usize| {
            let t = i as f32 / RATE as f32 * std::f32::consts::TAU * 130.0;
            (t.sin() + 0.5 * (2.0 * t).sin() + 0.3 * (3.0 * t).sin()) * 0.3
        };
        let pcm = Pcm { samples: Arc::new((0..RATE as usize * 2).map(wave).collect()), channels: 1, rate: RATE };
        // how strong a pitch is in a sound
        let level = |x: &[f32], hz: f32, rate: f32| {
            let (mut a, mut b) = (0.0f32, 0.0f32);
            for (i, v) in x.iter().enumerate() {
                let t = i as f32 * hz * std::f32::consts::TAU / rate;
                a += v * t.sin();
                b += v * t.cos();
            }
            (a * a + b * b).sqrt() * 2.0 / x.len() as f32
        };
        for out_rate in [48_000.0, 44_100.0] {
            for speed in [1.5, 2.0] {
                let x = played(&pcm, speed, out_rate);
                let seconds = x.len() as f64 / out_rate;
                assert!((seconds - 2.0 / speed).abs() < 0.01, "{speed}x lasts {seconds}");
                let x = &x[..x.len() - out_rate as usize / 20];
                assert!(level(x, 130.0, out_rate as f32) > 0.27, "{speed}x lost its pitch: {}", level(x, 130.0, out_rate as f32));
                let higher = 130.0 * speed as f32;
                assert!(level(x, higher, out_rate as f32) < level(&pcm.samples, higher, RATE as f32) + 0.03, "{speed}x went up in pitch");
                // no clicks: never a bigger jump between samples than the original has
                let jump = |x: &[f32]| x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
                assert!(jump(x) < jump(&pcm.samples) * 1.3, "{speed}x clicks: {}", jump(x));
            }
        }
        // normal speed is untouched
        let x = played(&pcm, 1.0, 48_000.0);
        assert!(x.iter().zip(pcm.samples.iter()).all(|(a, b)| (a - b).abs() < 1e-6));
    }

    #[test]
    fn waveform_has_the_shape() {
        let p = Pcm { samples: Arc::new((0..1000).map(|i| if i < 500 { 0.0 } else { 0.8 }).collect()), channels: 1, rate: 1000 };
        let w = p.waveform(10);
        assert_eq!(w.len(), 10);
        assert_eq!(w[0], 0);
        assert_eq!(w[9], 100);
    }

    #[test]
    fn resampling_keeps_length() {
        let x = vec![0.0f32; 44_100];
        assert_eq!(resample(&x, 1, 44_100, 48_000).len(), 48_000);
    }
}
