//! Built-in notification sounds, synthesized in code (no audio files are bundled).
//! Each one is written once as a small WAV file in the data folder and played from there.

use std::f32::consts::TAU;
use std::path::PathBuf;

const RATE: u32 = 44_100;

/// (id, name shown in the menu)
pub const PRESETS: &[(&str, &str)] = &[
    ("pop", "Pop"),
    ("ding", "Ding"),
    ("chime", "Chime"),
    ("bubble", "Bubble"),
    ("marimba", "Marimba"),
    ("bell", "Soft bell"),
    ("drop", "Drop"),
    ("blip", "Blip"),
    ("harp", "Harp"),
    ("glass", "Glass"),
    ("knock", "Knock"),
    ("pluck", "Pluck"),
    ("sparkle", "Sparkle"),
    ("whistle", "Whistle"),
];

/// The WAV file of a built-in sound, written on first use. None for an unknown id.
pub fn path(id: &str) -> Option<PathBuf> {
    let samples = render(id)?;
    let dir = crate::store::data_dir().join("preset-sounds");
    let p = dir.join(format!("{id}-v1.wav"));
    if !p.exists() {
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(&p, wav(&samples)).ok()?;
    }
    Some(p)
}

/// A struck note: partials as (frequency ratio, loudness, decay per second).
fn note(out: &mut [f32], start: f32, freq: f32, gain: f32, partials: &[(f32, f32, f32)]) {
    let s0 = (start * RATE as f32) as usize;
    for (i, o) in out.iter_mut().enumerate().skip(s0) {
        let t = (i - s0) as f32 / RATE as f32;
        let attack = (t / 0.004).min(1.0); // 4 ms fade-in avoids a click
        let mut v = 0.0;
        for &(ratio, amp, decay) in partials {
            v += amp * (TAU * freq * ratio * t).sin() * (-decay * t).exp();
        }
        *o += gain * attack * v;
    }
}

/// A sine whose pitch glides from `f0` to `f1` over `len` seconds.
fn glide(out: &mut [f32], start: f32, len: f32, f0: f32, f1: f32, gain: f32) {
    let s0 = (start * RATE as f32) as usize;
    let n = (len * RATE as f32) as usize;
    let mut phase = 0.0f32;
    for i in 0..n.min(out.len().saturating_sub(s0)) {
        let t = i as f32 / RATE as f32;
        let k = t / len;
        let f = f0 * (f1 / f0).powf(k);
        phase += TAU * f / RATE as f32;
        let env = (t / 0.003).min(1.0) * (1.0 - k).powi(2);
        out[s0 + i] += gain * env * phase.sin();
    }
}

/// A plucked string (Karplus-Strong): a burst of noise fed through a short, damped delay line.
fn pluck(out: &mut [f32], start: f32, freq: f32, gain: f32) {
    let s0 = (start * RATE as f32) as usize;
    let n = (RATE as f32 / freq).round() as usize;
    let mut seed = 0x2545_f491u32; // fixed seed, so the sound is the same every time
    let mut buf: Vec<f32> = (0..n)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as f32 / u32::MAX as f32 * 2.0 - 1.0
        })
        .collect();
    for (i, o) in out.iter_mut().skip(s0).enumerate() {
        let k = i % n;
        let y = buf[k];
        *o += gain * y;
        buf[k] = 0.996 * 0.5 * (y + buf[(k + 1) % n]);
    }
}

fn render(id: &str) -> Option<Vec<f32>> {
    let secs = match id {
        "pop" => 0.15,
        "ding" => 0.9,
        "chime" => 1.1,
        "bubble" => 0.35,
        "marimba" => 0.8,
        "bell" => 1.6,
        "drop" => 0.4,
        "blip" => 0.4,
        "harp" => 1.3,
        "glass" => 1.4,
        "knock" => 0.4,
        "pluck" => 1.0,
        "sparkle" => 0.8,
        "whistle" => 0.45,
        _ => return None,
    };
    let mut s = vec![0.0f32; (secs * RATE as f32) as usize];
    match id {
        "pop" => glide(&mut s, 0.0, 0.09, 950.0, 320.0, 0.9),
        "ding" => note(&mut s, 0.0, 1318.5, 0.6, &[(1.0, 1.0, 5.0), (2.0, 0.25, 9.0), (3.0, 0.08, 14.0)]),
        "chime" => {
            let bell = [(1.0, 1.0, 4.5), (2.76, 0.3, 9.0), (5.4, 0.1, 16.0)];
            note(&mut s, 0.0, 1046.5, 0.45, &bell); // C6
            note(&mut s, 0.16, 1568.0, 0.45, &bell); // G6
        }
        "bubble" => {
            glide(&mut s, 0.0, 0.11, 420.0, 1150.0, 0.7);
            glide(&mut s, 0.14, 0.12, 520.0, 1400.0, 0.7);
        }
        "marimba" => {
            let wood = [(1.0, 1.0, 9.0), (4.0, 0.35, 30.0), (10.0, 0.08, 60.0)];
            for (k, f) in [523.25, 659.25, 783.99].into_iter().enumerate() {
                note(&mut s, k as f32 * 0.1, f, 0.45, &wood); // C5 E5 G5
            }
        }
        "bell" => note(&mut s, 0.0, 880.0, 0.5, &[(1.0, 1.0, 2.6), (2.0, 0.3, 4.0), (3.0, 0.12, 6.0), (4.2, 0.05, 9.0)]),
        "drop" => {
            glide(&mut s, 0.0, 0.07, 700.0, 2300.0, 0.8);
            note(&mut s, 0.05, 1760.0, 0.25, &[(1.0, 1.0, 22.0)]);
        }
        "blip" => {
            let beep = [(1.0, 1.0, 28.0), (2.0, 0.1, 40.0)];
            note(&mut s, 0.0, 1479.98, 0.5, &beep); // F#6
            note(&mut s, 0.11, 1975.53, 0.5, &beep); // B6
        }
        "harp" => {
            let string = [(1.0, 1.0, 4.0), (2.0, 0.4, 7.0), (3.0, 0.15, 11.0)];
            for (k, f) in [523.25, 659.25, 783.99, 1046.5].into_iter().enumerate() {
                note(&mut s, k as f32 * 0.07, f, 0.35, &string); // C5 E5 G5 C6
            }
        }
        "glass" => note(&mut s, 0.0, 2093.0, 0.45, &[(1.0, 1.0, 3.5), (2.32, 0.4, 6.0), (4.25, 0.15, 10.0)]),
        "knock" => {
            let wood = [(1.0, 1.0, 35.0), (2.7, 0.5, 50.0), (5.1, 0.2, 80.0)];
            note(&mut s, 0.0, 240.0, 0.8, &wood);
            note(&mut s, 0.13, 240.0, 0.8, &wood);
        }
        "pluck" => {
            pluck(&mut s, 0.0, 392.0, 0.6); // G4
            pluck(&mut s, 0.12, 587.33, 0.5); // D5
        }
        "sparkle" => {
            let tine = [(1.0, 1.0, 10.0), (2.0, 0.2, 18.0)];
            for (k, f) in [1567.98, 2093.0, 2637.02, 3135.96].into_iter().enumerate() {
                note(&mut s, k as f32 * 0.05, f, 0.3, &tine); // G6 C7 E7 G7
            }
        }
        "whistle" => {
            glide(&mut s, 0.0, 0.11, 1100.0, 1700.0, 0.6);
            glide(&mut s, 0.17, 0.2, 1100.0, 2100.0, 0.6);
        }
        _ => unreachable!(),
    }
    // normalize to a comfortable level and fade the tail out
    let peak = s.iter().fold(0.0f32, |m, v| m.max(v.abs())).max(1e-6);
    let n = s.len();
    for (i, v) in s.iter_mut().enumerate() {
        let tail = ((n - i) as f32 / (0.03 * RATE as f32)).min(1.0);
        *v = *v / peak * 0.7 * tail;
    }
    Some(s)
}

/// 16-bit mono PCM WAV.
fn wav(samples: &[f32]) -> Vec<u8> {
    let data = samples.len() as u32 * 2;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&1u16.to_le_bytes()); // mono
    b.extend_from_slice(&RATE.to_le_bytes());
    b.extend_from_slice(&(RATE * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for v in samples {
        b.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_preset_renders_a_valid_wav() {
        for (id, _) in PRESETS {
            let s = render(id).unwrap();
            assert!(s.len() > RATE as usize / 10, "{id} too short");
            assert!(s.iter().all(|v| v.is_finite() && v.abs() <= 0.71), "{id} clips");
            assert!(s.iter().any(|v| v.abs() > 0.5), "{id} is silent");
            let w = wav(&s);
            assert_eq!(&w[..4], b"RIFF");
            assert_eq!(w.len(), 44 + s.len() * 2);
        }
        assert!(render("nope").is_none());
    }
}
