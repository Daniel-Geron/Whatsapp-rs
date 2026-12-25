//! The computer's side of a WhatsApp call. The protocol (signaling, the relay, encryption,
//! the MLOW codec) is whatsapp-rust's; this is the microphone and the speakers (cpal), a
//! pure-Rust Opus codec for the library (`rusty-opus`, as for voice notes), and the tones:
//! ringing while a call you made waits, a ringtone for one coming in, beeps when one ends.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use whatsapp_rust::async_channel;
use whatsapp_rust::wacore::voip::{ForeignAudioCodec, ForeignCodecError};

/// Calls carry 16 kHz mono in 60 ms frames.
pub const RATE: u32 = 16_000;
pub const FRAME: usize = 960;

// ------------------------------------------------------------------ Opus for the library

/// Standard Opus for calls whose other side speaks it (or that the app offers it on), set
/// up as whatsapp-rust sets up libopus: 16 kHz mono, VoIP, 24 kbit/s.
struct Opus {
    dec: rusty_opus::OpusDecoder,
    enc: Option<rusty_opus::OpusEncoder>,
    pcm: Vec<f32>,
    out: Vec<u8>,
}

fn make_opus(encoder: bool) -> Option<Box<dyn ForeignAudioCodec>> {
    let dec = rusty_opus::OpusDecoder::new(RATE as i32, 1).ok()?;
    let enc = if encoder {
        let mut e = rusty_opus::OpusEncoder::new(RATE as i32, 1, rusty_opus::Application::Voip).ok()?;
        e.bitrate_bps = 24_000;
        e.complexity = 5;
        Some(e)
    } else {
        None
    };
    Some(Box::new(Opus { dec, enc, pcm: vec![0.0; FRAME * 2], out: vec![0; 1275] }))
}

impl ForeignAudioCodec for Opus {
    fn decode(&mut self, payload: &[u8], out: &mut Vec<i16>) -> Result<(), ForeignCodecError> {
        let n = self.dec.decode(payload, FRAME * 2, &mut self.pcm).map_err(|_| ForeignCodecError::InvalidPayload)?;
        out.extend(self.pcm[..n].iter().map(|s| (s * 32767.0).clamp(-32768.0, 32767.0) as i16));
        Ok(())
    }

    fn conceal(&mut self, samples: usize, out: &mut Vec<i16>) {
        // the decoder's own guess at what was lost, silence if it has none
        let start = out.len();
        let n = samples.min(self.pcm.len());
        if let Ok(k) = self.dec.decode(&[], n, &mut self.pcm) {
            out.extend(self.pcm[..k.min(n)].iter().map(|s| (s * 32767.0).clamp(-32768.0, 32767.0) as i16));
        }
        out.resize(start + samples, 0);
    }

    fn encode(&mut self, pcm: &[i16], out: &mut Vec<u8>) -> Result<(), ForeignCodecError> {
        let enc = self.enc.as_mut().ok_or(ForeignCodecError::BadFrameSize)?;
        let f: Vec<f32> = pcm.iter().map(|&s| s as f32 / 32768.0).collect();
        let n = enc.encode(&f, pcm.len(), &mut self.out).map_err(|_| ForeignCodecError::BadFrameSize)?;
        out.extend_from_slice(&self.out[..n]);
        Ok(())
    }
}

/// Gives calls the Opus codec. Once, at start.
pub fn install() {
    let _ = whatsapp_rust::pdo::APP_OPUS.set(make_opus);
}

// ------------------------------------------------------------------ sound in and out

/// What plays besides the other person.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Tone {
    None = 0,
    /// A call you made is ringing on their side.
    Ringback = 1,
    /// A call is coming in.
    Ringtone = 2,
    /// The call ended (three beeps, then quiet).
    Ended = 3,
}

struct Shared {
    stop: AtomicBool,
    muted: AtomicBool,
    tone: AtomicU8,
    /// Loudness of the microphone and of the other person, 0-1 (f32 bits), for the meters.
    mic_level: AtomicU32,
    far_level: AtomicU32,
}

/// The ends of a call's sound that go to whatsapp-rust.
pub struct Ends {
    /// Microphone frames (16 kHz mono, 960 samples).
    pub mic: async_channel::Receiver<Vec<i16>>,
    /// Where the other person's decoded frames go.
    pub speaker: async_channel::Sender<Vec<i16>>,
}

/// The speakers, and the microphone while a call is on. Closes both when dropped.
pub struct CallAudio {
    shared: Arc<Shared>,
}

impl CallAudio {
    /// Opens the speakers, and with `mic` the microphone too (then the ends for the call
    /// come back). Fails when the device can't be opened.
    pub fn open(mic: bool, tone: Tone) -> Result<(CallAudio, Option<Ends>), String> {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            tone: AtomicU8::new(tone as u8),
            mic_level: AtomicU32::new(0),
            far_level: AtomicU32::new(0),
        });
        let (mic_tx, mic_rx) = async_channel::bounded::<Vec<i16>>(16);
        let (spk_tx, spk_rx) = async_channel::bounded::<Vec<i16>>(32);
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let sh = shared.clone();
        // cpal's streams stay on the thread that made them
        std::thread::Builder::new()
            .name("call-audio".into())
            .spawn(move || {
                if std::env::var_os("WRS_TEST_AUDIO").is_some() {
                    // automated tests (the test VM has no sound devices): silence in, nothing out
                    let _ = ready_tx.send(Ok(()));
                    let mut n = 0u32;
                    while !sh.stop.load(Ordering::Relaxed) {
                        if mic {
                            let _ = mic_tx.try_send(vec![0; FRAME]);
                        }
                        while spk_rx.try_recv().is_ok() {}
                        n += 1;
                        let level = if sh.muted.load(Ordering::Relaxed) { 0.0 } else { ((n as f32 * 0.7).sin() * 0.5 + 0.5) * 0.3 };
                        sh.mic_level.store(level.to_bits(), Ordering::Relaxed);
                        std::thread::sleep(std::time::Duration::from_millis(60));
                    }
                    return;
                }
                let played = Arc::new(Mutex::new(VecDeque::<f32>::new()));
                let out = match open_output(sh.clone(), played.clone()) {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                let input = if mic {
                    match open_input(sh.clone(), mic_tx) {
                        Ok(s) => Some(s),
                        Err(e) => {
                            let _ = ready_tx.send(Err(e));
                            return;
                        }
                    }
                } else {
                    None
                };
                let _ = ready_tx.send(Ok(()));
                // the other person's frames, from 16 kHz to the speakers' rate, into the
                // buffer the speakers play from
                let mut rs: Option<Resampler> = None;
                while !sh.stop.load(Ordering::Relaxed) {
                    while let Ok(frame) = spk_rx.try_recv() {
                        let Ok(mut q) = played.lock() else { break };
                        let rate = OUT_RATE.load(Ordering::Relaxed).max(8000);
                        let r = rs.get_or_insert_with(|| Resampler::new(RATE, rate));
                        let f: Vec<f32> = frame.iter().map(|&s| s as f32 / 32768.0).collect();
                        r.run(&f, |s| q.push_back(s));
                        // more than 400 ms behind: catch up, so the delay doesn't grow
                        let max = rate as usize * 2 / 5;
                        if q.len() > max {
                            let drop = q.len() - rate as usize * 3 / 20;
                            q.drain(..drop);
                        }
                    }
                    std::thread::sleep(std::time::Duration::from_millis(8));
                }
                drop(input);
                drop(out);
            })
            .map_err(|e| e.to_string())?;
        ready_rx.recv_timeout(std::time::Duration::from_secs(5)).map_err(|_| "The sound device didn't answer.".to_string())??;
        let ends = mic.then(|| Ends { mic: mic_rx, speaker: spk_tx });
        Ok((CallAudio { shared }, ends))
    }

    pub fn set_tone(&self, t: Tone) {
        self.shared.tone.store(t as u8, Ordering::Relaxed);
    }

    pub fn set_muted(&self, m: bool) {
        self.shared.muted.store(m, Ordering::Relaxed);
    }

    /// How loud you are right now, 0-1.
    pub fn mic_level(&self) -> f32 {
        f32::from_bits(self.shared.mic_level.load(Ordering::Relaxed))
    }

    /// How loud the other person is right now, 0-1.
    pub fn far_level(&self) -> f32 {
        f32::from_bits(self.shared.far_level.load(Ordering::Relaxed))
    }
}

impl Drop for CallAudio {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

/// The speakers' sample rate, once open.
static OUT_RATE: AtomicU32 = AtomicU32::new(48_000);

/// Streaming linear resampler: chunks in, samples out, no seams between chunks.
struct Resampler {
    step: f64,
    /// Where the next output sample is, in input samples after `prev`.
    t: f64,
    prev: f32,
}

impl Resampler {
    fn new(from: u32, to: u32) -> Resampler {
        Resampler { step: from as f64 / to as f64, t: 0.0, prev: 0.0 }
    }

    fn run(&mut self, input: &[f32], mut out: impl FnMut(f32)) {
        let len = input.len();
        if len == 0 {
            return;
        }
        let at = |k: usize| if k == 0 { self.prev } else { input[k - 1] };
        while self.t < len as f64 {
            let a = self.t as usize;
            let f = (self.t - a as f64) as f32;
            out(at(a) * (1.0 - f) + at(a + 1) * f);
            self.t += self.step;
        }
        self.t -= len as f64;
        self.prev = input[len - 1];
    }
}

fn level_store(a: &AtomicU32, peak: f32) {
    // a meter that falls back slowly
    let old = f32::from_bits(a.load(Ordering::Relaxed));
    a.store((peak * 3.0).min(1.0).max(old * 0.85).to_bits(), Ordering::Relaxed);
}

fn open_input(sh: Arc<Shared>, tx: async_channel::Sender<Vec<i16>>) -> Result<cpal::Stream, String> {
    if crate::sys::headless() {
        return Err("No microphone found.".into());
    }
    let device = cpal::default_host().default_input_device().ok_or("No microphone found.")?;
    let config = device.default_input_config().map_err(|e| format!("Can't use the microphone: {e}"))?;
    let channels = config.channels() as usize;
    let rate = config.sample_rate();
    fn build<T: SizedSample>(device: &cpal::Device, config: cpal::StreamConfig, channels: usize, rate: u32, sh: Arc<Shared>, tx: async_channel::Sender<Vec<i16>>) -> Result<cpal::Stream, String>
    where
        f32: FromSample<T>,
    {
        let mut rs = Resampler::new(rate, RATE);
        // two one-pole low-passes at 6.5 kHz keep what's above 8 kHz from folding back
        let a = 1.0 - (-2.0 * std::f32::consts::PI * 6500.0 / rate as f32).exp();
        let (mut lp1, mut lp2) = (0.0f32, 0.0f32);
        let mut frame: Vec<i16> = Vec::with_capacity(FRAME);
        // echo: while the other person is loud and you're not louder, your microphone is
        // mostly hearing the speakers, so it's turned down (headphones don't need it)
        let mut duck = 1.0f32;
        let mut mono: Vec<f32> = vec![];
        let data = move |data: &[T], _: &_| {
            mono.clear();
            let mut peak = 0.0f32;
            for f in data.chunks(channels.max(1)) {
                let s = f.iter().map(|&x| x.to_sample::<f32>()).sum::<f32>() / f.len() as f32;
                peak = peak.max(s.abs());
                lp1 += a * (s - lp1);
                lp2 += a * (lp1 - lp2);
                mono.push(lp2);
            }
            level_store(&sh.mic_level, peak);
            let far = f32::from_bits(sh.far_level.load(Ordering::Relaxed));
            let muted = sh.muted.load(Ordering::Relaxed);
            let target = if far > 0.08 && peak * 3.0 < far * 1.6 { 0.2 } else { 1.0 };
            rs.run(&mono, |s| {
                duck += (target - duck) * if target < duck { 0.02 } else { 0.002 };
                let v = if muted { 0.0 } else { s * duck };
                frame.push((v * 32767.0).clamp(-32768.0, 32767.0) as i16);
                if frame.len() == FRAME {
                    // a full queue means the call isn't taking them: drop, don't wait
                    let _ = tx.try_send(std::mem::replace(&mut frame, Vec::with_capacity(FRAME)));
                }
            });
        };
        let err = |e: cpal::Error| log::warn!("call microphone: {e}");
        device.build_input_stream(config, data, err, None).map_err(|e| format!("Can't use the microphone: {e}"))
    }
    let c = config.config();
    let stream = match config.sample_format() {
        SampleFormat::F32 => build::<f32>(&device, c, channels, rate, sh, tx),
        SampleFormat::I16 => build::<i16>(&device, c, channels, rate, sh, tx),
        SampleFormat::I32 => build::<i32>(&device, c, channels, rate, sh, tx),
        SampleFormat::U16 => build::<u16>(&device, c, channels, rate, sh, tx),
        f => Err(format!("The microphone's format ({f}) isn't supported.")),
    }?;
    stream.play().map_err(|e| format!("Can't start the microphone: {e}"))?;
    Ok(stream)
}

/// One sample of a tone `t` seconds after it started; the patterns repeat.
fn tone_sample(tone: Tone, t: f32) -> f32 {
    use std::f32::consts::TAU;
    // a soft start and end on every sound, so nothing clicks
    let env = |x: f32, len: f32| (x / 0.015).min(1.0).min(((len - x) / 0.03).max(0.0));
    match tone {
        Tone::None => 0.0,
        Tone::Ringback => {
            // 1.2 s of 425 Hz, then 3 s quiet
            let x = t % 4.2;
            if x < 1.2 {
                0.12 * env(x, 1.2) * (TAU * 425.0 * t).sin()
            } else {
                0.0
            }
        }
        Tone::Ringtone => {
            // three rising notes, a pause, again; every 2.6 s
            let x = t % 2.6;
            let notes = [(0.0, 659.25), (0.16, 830.61), (0.32, 987.77), (0.70, 659.25), (0.86, 830.61), (1.02, 987.77)];
            let mut v = 0.0;
            for (start, f) in notes {
                let d = x - start;
                if (0.0..0.6).contains(&d) {
                    let decay = (-d * 7.0).exp() * (d / 0.005).min(1.0);
                    v += 0.2 * decay * ((TAU * f * d).sin() + 0.3 * (TAU * 2.0 * f * d).sin());
                }
            }
            v
        }
        Tone::Ended => {
            // three short beeps, descending
            let beeps = [(0.0, 620.0), (0.25, 520.0), (0.5, 420.0)];
            let mut v = 0.0;
            for (start, f) in beeps {
                let d = t - start;
                if (0.0..0.16).contains(&d) {
                    v += 0.14 * env(d, 0.16) * (TAU * f * t).sin();
                }
            }
            v
        }
    }
}

fn open_output(sh: Arc<Shared>, played: Arc<Mutex<VecDeque<f32>>>) -> Result<cpal::Stream, String> {
    let device = cpal::default_host().default_output_device().ok_or("No speakers found.")?;
    let config = device.default_output_config().map_err(|e| format!("Can't play sound: {e}"))?;
    let out_ch = config.channels() as usize;
    let rate = config.sample_rate();
    OUT_RATE.store(rate, Ordering::Relaxed);
    fn build<T: SizedSample + FromSample<f32>>(device: &cpal::Device, config: cpal::StreamConfig, out_ch: usize, rate: u32, sh: Arc<Shared>, played: Arc<Mutex<VecDeque<f32>>>) -> Result<cpal::Stream, String> {
        // automated tests play silently
        let quiet = std::env::var_os("WRS_MUTE").is_some();
        let mut tone_was = Tone::None;
        let mut tone_t = 0u64;
        // after running dry, wait for 120 ms of sound before playing again (no stutter)
        let mut priming = true;
        let prime = rate as usize * 3 / 25;
        let data = move |out: &mut [T], _: &_| {
            let tone = match sh.tone.load(Ordering::Relaxed) {
                1 => Tone::Ringback,
                2 => Tone::Ringtone,
                3 => Tone::Ended,
                _ => Tone::None,
            };
            if tone != tone_was {
                tone_was = tone;
                tone_t = 0;
            }
            let mut q = played.lock().ok();
            if let Some(q) = q.as_ref() {
                if priming && q.len() >= prime {
                    priming = false;
                }
            }
            let mut peak = 0.0f32;
            for frame in out.chunks_mut(out_ch.max(1)) {
                let voice = match q.as_mut() {
                    Some(q) if !priming => match q.pop_front() {
                        Some(s) => s,
                        None => {
                            priming = true;
                            0.0
                        }
                    },
                    _ => 0.0,
                };
                peak = peak.max(voice.abs());
                let t = tone_t as f32 / rate as f32;
                tone_t += 1;
                let mut v = voice + tone_sample(tone, t);
                if quiet {
                    v = 0.0;
                }
                let v = v.clamp(-1.0, 1.0);
                frame.iter_mut().for_each(|s| *s = T::from_sample(v));
            }
            level_store(&sh.far_level, peak);
            // the end beeps play once
            if tone == Tone::Ended && tone_t as f32 / rate as f32 > 0.8 {
                sh.tone.store(Tone::None as u8, Ordering::Relaxed);
            }
        };
        let err = |e: cpal::Error| log::warn!("call speakers: {e}");
        device.build_output_stream(config, data, err, None).map_err(|e| format!("Can't play sound: {e}"))
    }
    let c = config.config();
    let stream = match config.sample_format() {
        SampleFormat::F32 => build::<f32>(&device, c, out_ch, rate, sh, played),
        SampleFormat::I16 => build::<i16>(&device, c, out_ch, rate, sh, played),
        SampleFormat::I32 => build::<i32>(&device, c, out_ch, rate, sh, played),
        SampleFormat::U16 => build::<u16>(&device, c, out_ch, rate, sh, played),
        f => Err(format!("The speakers' format ({f}) isn't supported.")),
    }?;
    stream.play().map_err(|e| format!("Can't play sound: {e}"))?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampling_in_chunks_matches_one_go() {
        let input: Vec<f32> = (0..4800).map(|i| (i as f32 * 0.01).sin()).collect();
        let mut whole = vec![];
        Resampler::new(48_000, 16_000).run(&input, |s| whole.push(s));
        let mut parts = vec![];
        let mut r = Resampler::new(48_000, 16_000);
        for c in input.chunks(441) {
            r.run(c, |s| parts.push(s));
        }
        assert_eq!(whole.len(), 1600);
        assert_eq!(parts.len(), whole.len());
        assert!(whole.iter().zip(&parts).all(|(a, b)| (a - b).abs() < 1e-5));
    }

    #[test]
    fn opus_frames_survive_a_round_trip() {
        let mut c = make_opus(true).unwrap();
        let pcm: Vec<i16> = (0..FRAME).map(|i| ((i as f32 * 0.12).sin() * 8000.0) as i16).collect();
        let mut packet = vec![];
        c.encode(&pcm, &mut packet).unwrap();
        assert!(!packet.is_empty() && packet.len() < 400, "{} bytes", packet.len());
        let mut back = vec![];
        c.decode(&packet, &mut back).unwrap();
        assert_eq!(back.len(), FRAME);
        let mut lost = vec![];
        c.conceal(FRAME, &mut lost);
        assert_eq!(lost.len(), FRAME);
    }

    #[test]
    fn tones_stay_in_range() {
        for tone in [Tone::Ringback, Tone::Ringtone, Tone::Ended] {
            let peak = (0..48_000 * 5).map(|i| tone_sample(tone, i as f32 / 48_000.0).abs()).fold(0.0, f32::max);
            assert!(peak > 0.05 && peak < 0.9, "{tone:?} {peak}");
        }
    }
}
