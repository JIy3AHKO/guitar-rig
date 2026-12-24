//! YIN pitch detection and note names.

pub const FRAME_LEN: usize = 2048;
const WINDOW: usize = 1024;
const YIN_THRESHOLD: f32 = 0.15;
const GATE_RMS: f32 = 0.003; // ~ -50 dBFS
const MAX_TAU: usize = FRAME_LEN - WINDOW - 1;

/// YIN pitch estimate, between `min_freq` and `max_freq`, of `frame`
/// (length >= WINDOW + MAX_TAU + 1) at `rate` Hz.
pub fn detect_pitch(frame: &[f32], diff: &mut [f32], rate: f32, min_freq: f32, max_freq: f32) -> Option<f32> {
    // Use the most recent part of the frame for the analysis window.
    let start = frame.len() - WINDOW - MAX_TAU - 1;
    let x = &frame[start..];

    let rms = (x[..WINDOW].iter().map(|v| v * v).sum::<f32>() / WINDOW as f32).sqrt();
    if rms < GATE_RMS {
        return None;
    }

    let min_tau = ((rate / max_freq) as usize).max(2);
    let max_tau = ((rate / min_freq) as usize).min(MAX_TAU);

    // Difference function + cumulative mean normalisation.
    diff[0] = 1.0;
    let mut running = 0.0;
    for tau in 1..=max_tau {
        let mut d = 0.0;
        for j in 0..WINDOW {
            let delta = x[j] - x[j + tau];
            d += delta * delta;
        }
        running += d;
        diff[tau] = if running > 0.0 { d * tau as f32 / running } else { 1.0 };
    }

    // First dip below the threshold, then walk down to its local minimum.
    let mut tau = min_tau;
    let mut found = None;
    while tau < max_tau {
        if diff[tau] < YIN_THRESHOLD {
            while tau + 1 < max_tau && diff[tau + 1] < diff[tau] {
                tau += 1;
            }
            found = Some(tau);
            break;
        }
        tau += 1;
    }
    let tau = found?;

    // Parabolic interpolation for sub-sample accuracy.
    let refined = if tau > 1 && tau < max_tau {
        let (a, b, c) = (diff[tau - 1], diff[tau], diff[tau + 1]);
        let denom = a - 2.0 * b + c;
        if denom.abs() > 1.0e-9 {
            tau as f32 + 0.5 * (a - c) / denom
        } else {
            tau as f32
        }
    } else {
        tau as f32
    };

    Some(rate / refined)
}

const NOTE_NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

/// Convert a frequency to (note name, octave, cents offset).
pub fn note_for_frequency(freq: f32, reference: f32) -> (&'static str, i32, f32) {
    let midi = 69.0 + 12.0 * (freq / reference).log2();
    let nearest = midi.round();
    let cents = (midi - nearest) * 100.0;
    let n = nearest as i32;
    (NOTE_NAMES[n.rem_euclid(12) as usize], n.div_euclid(12) - 1, cents)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_names() {
        let (n, o, c) = note_for_frequency(440.0, 440.0);
        assert_eq!((n, o), ("A", 4));
        assert!(c.abs() < 0.01);
        let (n, o, _) = note_for_frequency(82.41, 440.0);
        assert_eq!((n, o), ("E", 2));
    }
}
