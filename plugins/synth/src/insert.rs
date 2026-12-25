//! Effects that every voice has for itself.

use nih_plug::prelude::Enum;
use std::f32::consts::TAU;

use crate::delay::DelayLine;
use crate::Frame;

const MAX_DELAY_SECONDS: f32 = 0.1;
const MAX_SHIFT_HZ: f32 = 2000.0;

#[derive(Clone, Copy, Debug, Enum, PartialEq)]
pub enum InsertKind {
    #[id = "off"]
    Off,
    #[id = "sine"]
    #[name = "Sine shaper"]
    Sine,
    #[id = "fold"]
    #[name = "Wavefolder"]
    Fold,
    #[id = "crush"]
    #[name = "Bitcrusher"]
    Crush,
    #[id = "hold"]
    #[name = "Sample & hold"]
    Hold,
    #[id = "shift"]
    #[name = "Frequency shifter"]
    Shift,
    #[id = "delay"]
    Delay,
}

impl InsertKind {
    /// What the amount does.
    pub fn label(self) -> &'static str {
        match self {
            InsertKind::Off => "Amount",
            InsertKind::Sine | InsertKind::Fold => "Drive",
            InsertKind::Crush => "Crush",
            InsertKind::Hold => "Rate",
            InsertKind::Shift => "Shift",
            InsertKind::Delay => "Time",
        }
    }
}

/// Second-order allpasses that turn the phase by 90° between the two chains
/// (by Olli Niemitalo).
const HILBERT: [[f32; 4]; 2] = [
    [0.692_387_8, 0.936_065_4, 0.988_229_5, 0.998_748_8],
    [0.402_192_1, 0.856_171_1, 0.972_290_95, 0.995_288_5],
];

/// One channel.
#[derive(Clone, Copy, Default)]
struct Hilbert {
    /// Inputs and outputs of the last two samples, by chain and stage.
    history: [[[f32; 4]; 4]; 2],
    delayed: f32,
}

impl Hilbert {
    fn process(&mut self, x: f32) -> (f32, f32) {
        let mut out = [x; 2];
        for ((y, stages), coefs) in out.iter_mut().zip(&mut self.history).zip(HILBERT) {
            for ([x1, x2, y1, y2], a) in stages.iter_mut().zip(coefs) {
                let next = a * a * (*y + *y2) - *x2;
                (*x2, *x1) = (*x1, *y);
                (*y2, *y1) = (*y1, next);
                *y = next;
            }
        }
        (std::mem::replace(&mut self.delayed, out[0]), out[1])
    }
}

pub struct Insert {
    sr: f32,
    delay: [DelayLine; 2],
    held: Frame,
    /// Phase of the sample & hold or of the frequency shifter.
    phase: f32,
    hilbert: [Hilbert; 2],
}

impl Insert {
    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            delay: std::array::from_fn(|_| DelayLine::new((sr * MAX_DELAY_SECONDS) as usize)),
            held: [0.0; 2],
            phase: 0.0,
            hilbert: Default::default(),
        }
    }

    pub fn reset(&mut self) {
        self.delay.iter_mut().for_each(DelayLine::reset);
        self.held = [0.0; 2];
        self.phase = 0.0;
        self.hilbert = Default::default();
    }

    #[inline]
    pub fn process(&mut self, kind: InsertKind, x: Frame, mix: f32, amount: f32) -> Frame {
        let wet = match kind {
            InsertKind::Off => return x,
            InsertKind::Sine => x.map(|x| (x * TAU / 4.0 * (1.0 + 7.0 * amount)).sin()),
            InsertKind::Fold => x.map(|x| {
                let t = x * (1.0 + 7.0 * amount);
                1.0 - 4.0 * (((t + 1.0) / 4.0).rem_euclid(1.0) - 0.5).abs()
            }),
            InsertKind::Crush => {
                let levels = 2f32.powf(11.0 * (1.0 - amount));
                x.map(|x| (x * levels).round() / levels)
            }
            InsertKind::Hold => {
                // From 16 kHz down to 125 Hz.
                self.phase += 16_000.0 * 2f32.powf(-7.0 * amount) / self.sr;
                if self.phase >= 1.0 {
                    self.phase = self.phase.fract();
                    self.held = x;
                }
                self.held
            }
            InsertKind::Shift => {
                let bipolar = amount * 2.0 - 1.0;
                self.phase = (self.phase + bipolar.powi(3) * MAX_SHIFT_HZ / self.sr).rem_euclid(1.0);
                let (sin, cos) = (TAU * self.phase).sin_cos();
                std::array::from_fn(|ch| {
                    let (re, im) = self.hilbert[ch].process(x[ch]);
                    re * cos + im * sin
                })
            }
            InsertKind::Delay => std::array::from_fn(|ch| {
                let samples = self.sr * MAX_DELAY_SECONDS * 0.01f32.powf(1.0 - amount);
                let y = self.delay[ch].read(samples);
                self.delay[ch].push(x[ch] + y * 0.5);
                y
            }),
        };
        [0, 1].map(|ch| x[ch] + (wet[ch] - x[ch]) * mix)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    fn run(kind: InsertKind, amount: f32, input: impl Fn(f32) -> f32) -> Vec<f32> {
        let mut insert = Insert::new(SR);
        (0..48_000).map(|i| insert.process(kind, [input(i as f32 / SR); 2], 1.0, amount)[0]).collect()
    }

    #[test]
    fn shifts_the_frequency() {
        // The cube of 0.5 × 2 kHz = 250 Hz.
        for (amount, hz) in [(0.75, 1250.0), (0.25, 750.0), (0.5, 1000.0)] {
            let out = run(InsertKind::Shift, amount, |t| (TAU * 1000.0 * t).sin());
            let rising = out[24_000..].windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f32 * 2.0;
            assert!((rising - hz).abs() <= 4.0, "{rising} Hz instead of {hz}");
            let peak = out[24_000..].iter().fold(0.0f32, |max, x| max.max(x.abs()));
            assert!((peak - 1.0).abs() < 0.05, "the other sideband is left: {peak}");
        }
    }

    #[test]
    fn all_change_the_sound_and_stay_bounded() {
        for i in 1..InsertKind::variants().len() {
            for amount in [0.0, 0.7, 1.0] {
                let kind = InsertKind::from_index(i);
                let input = |t: f32| 0.9 * (TAU * 220.0 * t).sin();
                let out = run(kind, amount, input);
                assert!(out.iter().all(|x| x.abs() <= 2.0), "{kind:?}");
                let changed = out.iter().enumerate().any(|(i, x)| (x - input(i as f32 / SR)).abs() > 1e-4);
                // The wavefolder is clean until it's driven.
                assert!(changed || kind == InsertKind::Fold && amount == 0.0, "{kind:?} at {amount}");
            }
        }
    }
}
