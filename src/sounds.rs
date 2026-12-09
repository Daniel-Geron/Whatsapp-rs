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

fn render(id: &str) -> Option<Vec<f32>> {
    let secs = match id {
        "pop" => 0.15,
        "ding" => 0.9,
        "chime" => 1.1,
        "bubble" => 0.35,
        "marimba" => 0.8,
        "bell" => 1.6,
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
