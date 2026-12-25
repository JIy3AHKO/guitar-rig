//! The filters of a voice.

use nih_plug::prelude::{util, Enum};
use pedal::shaper::AdaaTanh;
use std::f32::consts::{PI, SQRT_2};

use crate::delay::DelayLine;
use crate::Frame;

/// The comb filter is tuned down to this frequency.
const COMB_MIN_HZ: f32 = 19.0;

#[derive(Clone, Copy, Debug, Enum, PartialEq)]
pub enum FilterKind {
    #[id = "off"]
    Off,
    #[id = "lp12"]
    #[name = "Lowpass 12"]
    Lowpass12,
    #[id = "lp24"]
    #[name = "Lowpass 24"]
    Lowpass24,
    #[id = "hp12"]
    #[name = "Highpass 12"]
    Highpass12,
    #[id = "hp24"]
    #[name = "Highpass 24"]
    Highpass24,
    #[id = "bandpass"]
    Bandpass,
    #[id = "notch"]
    Notch,
    /// A lowpass that howls: its resonance feeds a saturated band.
    #[id = "howl"]
    Howl,
    /// A saturated ladder.
    #[id = "acid"]
    Acid,
    #[id = "comb"]
    Comb,
}

/// A value that changes linearly during a block.
#[derive(Clone, Copy, Default)]
pub struct Ramp {
    pub value: f32,
    step: f32,
}

impl Ramp {
    pub fn new(from: f32, to: f32, samples: usize) -> Self {
        Self { value: from, step: (to - from) / samples as f32 }
    }

    #[inline]
    pub fn next(&mut self) -> f32 {
        self.value += self.step;
        self.value
    }
}

/// Zero-delay state-variable filter: (lowpass, bandpass, highpass).
#[inline]
fn svf(s: &mut [f32], x: f32, g: f32, k: f32) -> (f32, f32, f32) {
    let a1 = 1.0 / (1.0 + g * (g + k));
    let v3 = x - s[1];
    let band = a1 * (s[0] + g * v3);
    let low = s[1] + g * band;
    s[0] = 2.0 * band - s[0];
    s[1] = 2.0 * low - s[1];
    (low, band, x - k * band - low)
}

/// Zero-delay ladder of four one-poles, with the saturation at its input.
#[inline]
fn ladder(s: &mut [f32; 4], x: f32, g: f32, k: f32) -> f32 {
    let a = g / (1.0 + g);
    let rest = s.iter().fold(0.0, |sum, s| sum * a + s / (1.0 + g));
    let mut y = ((x - k * rest) / (1.0 + k * a.powi(4))).tanh();
    for s in s {
        let v = (y - *s) * a;
        y = v + *s;
        *s = y + v;
    }
    y
}

pub struct Filter {
    sr: f32,
    kind: FilterKind,
    /// The frequency, as the integrator gain or as the length of the comb.
    tuning: Ramp,
    resonance: f32,
    drive: f32,
    state: [[f32; 4]; 2],
    comb: [DelayLine; 2],
    shaper: [AdaaTanh; 2],
}

impl Filter {
    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            kind: FilterKind::Off,
            tuning: Ramp::default(),
            resonance: 0.0,
            drive: 0.0,
            state: Default::default(),
            comb: std::array::from_fn(|_| DelayLine::new((sr / COMB_MIN_HZ) as usize)),
            shaper: Default::default(),
        }
    }

    pub fn reset(&mut self) {
        self.kind = FilterKind::Off;
        self.state = Default::default();
        self.comb.iter_mut().for_each(DelayLine::reset);
        self.shaper = Default::default();
    }

    /// Call before each block. The cutoff is a (fractional) note.
    pub fn set(&mut self, kind: FilterKind, cutoff: f32, resonance: f32, drive: f32, samples: usize) {
        let hz = util::f32_midi_note_to_freq(cutoff);
        let tuning = if kind == FilterKind::Comb { self.sr / hz } else { (PI * (hz / self.sr).min(0.45)).tan() };
        let from = if kind == self.kind { self.tuning.value } else { tuning };
        self.kind = kind;
        self.tuning = Ramp::new(from, tuning, samples);
        self.resonance = resonance;
        self.drive = drive;
    }

    /// `fm` changes the cutoff, as a factor.
    #[inline]
    pub fn process(&mut self, x: Frame, fm: f32) -> Frame {
        let tuning = self.tuning.next();
        if self.kind == FilterKind::Off {
            return x;
        }
        let g = (tuning * fm).clamp(1.0e-4, 6.3);
        let r = self.resonance;
        // From maximally flat to 20 dB of resonance.
        let damping = SQRT_2 * (1.0 - r) + 0.1 * r;
        let steep = 0.765 * (1.0 - r) + 0.1 * r;

        std::array::from_fn(|ch| {
            let mut x = x[ch];
            if self.drive > 0.0 {
                let gain = 1.0 + 15.0 * self.drive * self.drive;
                let driven = self.shaper[ch].process(x * gain) / gain.sqrt();
                x += (driven - x) * (self.drive * 4.0).min(1.0);
            }
            let s = &mut self.state[ch];
            match self.kind {
                FilterKind::Off => x,
                FilterKind::Lowpass12 => svf(s, x, g, damping).0,
                FilterKind::Lowpass24 => {
                    let x = svf(&mut s[2..], x, g, 1.848).0;
                    svf(s, x, g, steep).0
                }
                FilterKind::Highpass12 => svf(s, x, g, damping).2,
                FilterKind::Highpass24 => {
                    let x = svf(&mut s[2..], x, g, 1.848).2;
                    svf(s, x, g, steep).2
                }
                FilterKind::Bandpass => damping * svf(s, x, g, damping).1,
                FilterKind::Notch => x - damping * svf(s, x, g, damping).1,
                FilterKind::Howl => {
                    let y = svf(s, x, g, SQRT_2 * (1.0 - r) - 0.2 * r).0;
                    // Undamped at the most: only this keeps it from growing forever.
                    s[0] = s[0].tanh();
                    y
                }
                // The bass would get lost with more resonance.
                FilterKind::Acid => ladder(s, x * (1.0 + 2.0 * r), g, 4.2 * r),
                FilterKind::Comb => {
                    let delayed = self.comb[ch].read((tuning / fm).max(1.0));
                    // A little damping, like a string.
                    s[0] += (delayed - s[0]) * 0.8;
                    self.comb[ch].push(x + s[0] * r * 0.98);
                    (x + s[0]) * 0.7
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    const SR: f32 = 48_000.0;

    /// The gain at a frequency, in dB.
    fn gain(kind: FilterKind, cutoff_hz: f32, resonance: f32, hz: f32) -> f32 {
        let mut filter = Filter::new(SR);
        filter.set(kind, util::freq_to_midi_note(cutoff_hz), resonance, 0.0, 1);
        filter.tuning.step = 0.0;
        // Quiet, so that nothing saturates.
        let out: Vec<f32> =
            (0..48_000).map(|i| filter.process([0.001 * (TAU * hz * i as f32 / SR).sin(); 2], 1.0)[0]).collect();
        let peak = out[24_000..].iter().fold(0.0f32, |max, x| max.max(x.abs()));
        20.0 * (peak / 0.001).log10()
    }

    #[test]
    fn slopes() {
        use FilterKind::*;
        for (kind, pass, stop, db) in [
            (Lowpass12, 100.0, 4000.0, -24.0),
            (Lowpass24, 100.0, 4000.0, -48.0),
            (Highpass12, 7900.0, 250.0, -24.0),
            (Highpass24, 7900.0, 250.0, -48.0),
            (Acid, 50.0, 4000.0, -48.0),
        ] {
            let (passed, stopped) = (gain(kind, 1000.0, 0.0, pass), gain(kind, 1000.0, 0.0, stop));
            assert!(passed.abs() < 0.5, "{kind:?} passes {passed} dB");
            assert!((stopped - db).abs() < 2.0, "{kind:?} stops {stopped} dB");
        }
        assert!(gain(Bandpass, 1000.0, 0.5, 1000.0).abs() < 0.1);
        assert!(gain(Bandpass, 1000.0, 0.5, 100.0) < -20.0);
        assert!(gain(Notch, 1000.0, 0.5, 1000.0) < -40.0);
        assert!(gain(Notch, 1000.0, 0.5, 100.0).abs() < 0.5);
    }

    #[test]
    fn resonance_is_at_the_cutoff() {
        use FilterKind::*;
        for kind in [Lowpass12, Lowpass24, Highpass12, Highpass24, Howl, Acid, Comb] {
            let r = if kind == Howl { 0.8 } else { 0.9 };
            let at = gain(kind, 1000.0, r, 1000.0);
            assert!(at > gain(kind, 1000.0, r, 850.0) + 3.0 && at > gain(kind, 1000.0, r, 1180.0) + 3.0, "{kind:?}");
        }
    }

    #[test]
    fn bounded_whatever_the_cutoff_does() {
        for i in 0..FilterKind::variants().len() {
            let kind = FilterKind::from_index(i);
            let mut filter = Filter::new(SR);
            let mut peak = 0.0f32;
            for block in 0..3000 {
                let cutoff = 75.0 + 60.0 * (block as f32 * 0.37).sin();
                filter.set(kind, cutoff, 1.0, (block % 5) as f32 / 4.0, 32);
                for i in 0..32 {
                    let x = if i < 16 { 1.0 } else { -1.0 };
                    let y = filter.process([x; 2], 1.0 + 0.9 * (i as f32).sin())[0];
                    assert!(y.is_finite());
                    peak = peak.max(y.abs());
                }
            }
            assert!(peak > 0.1 && peak < 60.0, "{kind:?}: {peak}");
        }
    }
}
