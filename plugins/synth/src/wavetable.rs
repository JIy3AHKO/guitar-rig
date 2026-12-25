//! The wavetables. They are computed rather than loaded: each one is a waveform
//! that changes from the first to the last of its `FRAMES`.

use nih_plug::prelude::Enum;
use realfft::{num_complex::Complex, RealFftPlanner};
use std::f32::consts::TAU;
use std::sync::LazyLock;

pub const FRAMES: usize = 32;
const SIZE: usize = 2048;
/// Harmonics at level 0. Every further level has half as many, down to a sine, so
/// that there is one for each octave that doesn't alias.
pub const HARMONICS: usize = 512;
pub const LEVELS: usize = 10;

#[derive(Clone, Copy, Debug, Enum, PartialEq)]
pub enum Table {
    /// Sine, triangle, saw, square.
    #[id = "basic"]
    Basic,
    /// A square that narrows to a thin pulse.
    #[id = "pulse"]
    Pulse,
    /// A hard-synced saw.
    #[id = "sync"]
    Sync,
    /// A sine with more and more phase modulation.
    #[id = "fm"]
    #[name = "FM"]
    Fm,
    /// A, E, I, O, U.
    #[id = "vowel"]
    Vowel,
    /// A cluster of harmonics that climbs the series.
    #[id = "climb"]
    Climb,
    /// A sine sampled at a lower and lower rate.
    #[id = "grit"]
    Grit,
    /// Overdriven, for basses.
    #[id = "growl"]
    Growl,
}

/// One cycle of the tables that are defined by their waveform.
fn wave(table: Table, m: f32, t: f32) -> f32 {
    let sine = |x: f32| (TAU * x).sin();
    let saw = |x: f32| 1.0 - 2.0 * x.fract();
    match table {
        Table::Basic => {
            let triangle = 1.0 - 4.0 * ((t + 0.25).fract() - 0.5).abs();
            let shapes = [sine(t), triangle, saw(t), if t < 0.5 { 1.0 } else { -1.0 }];
            let i = (m * 3.0).min(2.0) as usize;
            shapes[i] + (shapes[i + 1] - shapes[i]) * (m * 3.0 - i as f32)
        }
        Table::Pulse => if t < 0.5 - 0.47 * m { 1.0 } else { -1.0 },
        Table::Sync => saw(t * (1.0 + 7.0 * m)),
        Table::Fm => sine(t + 0.8 * m * sine(2.0 * t)),
        Table::Grit => {
            let steps = 64.0 * 2f32.powf(-4.0 * m);
            sine((t * steps).floor() / steps)
        }
        Table::Growl => (4.0 * (sine(t + 0.5 * m * sine(3.0 * t)) + 0.6 * sine(2.0 * t + m))).tanh(),
        Table::Vowel | Table::Climb => unreachable!("defined by harmonics"),
    }
}

/// How strong a harmonic is in the tables that are defined by their spectrum.
fn harmonic(table: Table, m: f32, n: f32) -> Option<f32> {
    match table {
        Table::Vowel => {
            const FORMANTS: [[f32; 3]; 5] = [
                [730.0, 1090.0, 2440.0],
                [530.0, 1840.0, 2480.0],
                [270.0, 2290.0, 3010.0],
                [570.0, 840.0, 2410.0],
                [300.0, 870.0, 2240.0],
            ];
            let i = (m * 4.0).min(3.0) as usize;
            let formants = [0, 1, 2].map(|k| {
                let (from, to) = (FORMANTS[i][k], FORMANTS[i + 1][k]);
                from * (to / from).powf(m * 4.0 - i as f32)
            });
            // As sung at 110 Hz.
            let peak = |f: f32, width: f32| (-((n * 110.0 - f) / width).powi(2)).exp();
            let [a, b, c] = formants;
            Some(0.15 / n + peak(a, 130.0) + 0.6 * peak(b, 160.0) + 0.35 * peak(c, 220.0))
        }
        Table::Climb => {
            let center = 24f32.powf(m);
            Some((-((n - center) / (0.4 + 0.12 * center)).powi(2)).exp() + if n == 1.0 { 0.3 } else { 0.0 })
        }
        _ => None,
    }
}

/// Samples by level, frame and position. Every cycle has its first sample once
/// more at the end, for the interpolation.
pub struct Wavetable(Vec<f32>);

impl Wavetable {
    fn new(table: Table, planner: &mut RealFftPlanner<f32>) -> Self {
        let forward = planner.plan_fft_forward(SIZE);
        let inverse = planner.plan_fft_inverse(SIZE);
        let mut data = vec![0.0; LEVELS * FRAMES * (SIZE + 1)];
        for frame in 0..FRAMES {
            let m = frame as f32 / (FRAMES - 1) as f32;
            let mut spectrum = forward.make_output_vec();
            if harmonic(table, m, 1.0).is_some() {
                for (n, bin) in spectrum.iter_mut().enumerate().skip(1) {
                    *bin = Complex::new(0.0, -harmonic(table, m, n as f32).unwrap());
                }
            } else {
                let mut cycle: Vec<f32> = (0..SIZE).map(|i| wave(table, m, i as f32 / SIZE as f32)).collect();
                forward.process(&mut cycle, &mut spectrum).unwrap();
            }
            spectrum[0] = Complex::default();

            let mut gain = 0.0;
            for level in 0..LEVELS {
                spectrum[(HARMONICS >> level) + 1..].fill(Complex::default());
                let mut cycle = inverse.make_output_vec();
                inverse.process(&mut spectrum.clone(), &mut cycle).unwrap();
                if level == 0 {
                    gain = 1.0 / cycle.iter().fold(0.0f32, |max, x| max.max(x.abs()));
                }
                let out = &mut data[(level * FRAMES + frame) * (SIZE + 1)..][..SIZE + 1];
                for (i, out) in out.iter_mut().enumerate() {
                    *out = cycle[i % SIZE] * gain;
                }
            }
        }
        Self(data)
    }

    /// Reads at `phase` (0 to 1), blending between frames and between levels.
    #[inline]
    pub fn read(&self, level: f32, frame: f32, phase: f32) -> f32 {
        let split = |x: f32| (x as usize, x - (x as usize) as f32);
        let (i, t) = split(phase * SIZE as f32);
        let (frame, between_frames) = split(frame);
        let (level, between_levels) = split(level);
        let sample = |level: usize, frame: usize| {
            let at = (level * FRAMES + frame) * (SIZE + 1) + (i & (SIZE - 1));
            let pair = &self.0[at..at + 2];
            pair[0] + (pair[1] - pair[0]) * t
        };
        blend(level, between_levels, |level| blend(frame, between_frames, |frame| sample(level, frame)))
    }
}

/// What `read` gives at `i + t`. The next one isn't read (it may not exist) if `t` is 0.
#[inline]
fn blend(i: usize, t: f32, read: impl Fn(usize) -> f32) -> f32 {
    let a = read(i);
    if t > 0.0 { a + (read(i + 1) - a) * t } else { a }
}

/// By index of [`Table`]. Shared by all instances of the plugin.
pub static TABLES: LazyLock<Vec<Wavetable>> = LazyLock::new(|| {
    let mut planner = RealFftPlanner::new();
    (0..Table::variants().len()).map(|i| Wavetable::new(Table::from_index(i), &mut planner)).collect()
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_frame_is_normalised_and_different() {
        for (i, table) in TABLES.iter().enumerate() {
            let cycle = |frame: usize| -> Vec<f32> {
                (0..SIZE).map(|i| table.read(0.0, frame as f32, i as f32 / SIZE as f32)).collect()
            };
            for frame in 0..FRAMES {
                let x = cycle(frame);
                let peak = x.iter().fold(0.0f32, |max, x| max.max(x.abs()));
                assert!((peak - 1.0).abs() < 1e-3, "table {i} frame {frame}: peak {peak}");
                assert!((x.iter().sum::<f32>() / SIZE as f32).abs() < 1e-3, "table {i} frame {frame}: DC");
            }
            let changed = cycle(0).iter().zip(cycle(FRAMES - 1)).fold(0.0f32, |max, (a, b)| max.max((a - b).abs()));
            assert!(changed > 0.3, "table {i} doesn't change");
        }
    }

    #[test]
    fn the_last_level_is_a_sine() {
        let saw = &TABLES[Table::Basic.to_index()];
        let frame = (FRAMES - 1) as f32 * 2.0 / 3.0;
        let amplitude = saw.read(LEVELS as f32 - 1.0, frame, 0.25);
        for i in 0..100 {
            let t = i as f32 / 100.0;
            let x = saw.read(LEVELS as f32 - 1.0, frame, t);
            assert!((x - amplitude * (TAU * t).sin()).abs() < 0.01);
        }
    }
}
