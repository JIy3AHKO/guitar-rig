//! Effects for all voices together.

use nih_plug::prelude::{util, Enum};
use pedal::filters::{Biquad, BiquadCoefs, OnePoleLp};
use pedal::reverb::Tank;
use pedal::shaper::AdaaTanh;
use std::f32::consts::{PI, TAU};

use crate::delay::DelayLine;
use crate::modulation::division;
use crate::Frame;

const MAX_DELAY_SECONDS: f32 = 2.0;
/// How far apart the channels of the reverb are, in samples at 44.1 kHz.
const REVERB_SPREAD: usize = 23;
const PHASER_STAGES: usize = 6;

#[derive(Clone, Copy, Debug, Enum, PartialEq)]
pub enum FxKind {
    #[id = "off"]
    Off,
    #[id = "chorus"]
    Chorus,
    #[id = "flanger"]
    Flanger,
    #[id = "phaser"]
    Phaser,
    #[id = "delay"]
    Delay,
    #[id = "delay_sync"]
    #[name = "Delay (sync)"]
    DelaySync,
    #[id = "reverb"]
    Reverb,
    #[id = "tube"]
    Tube,
}

impl FxKind {
    /// What the three controls do.
    pub fn labels(self) -> [&'static str; 3] {
        match self {
            FxKind::Off => ["A", "B", "C"],
            FxKind::Chorus => ["Rate", "Depth", "Width"],
            FxKind::Flanger | FxKind::Phaser => ["Rate", "Depth", "Feedback"],
            FxKind::Delay | FxKind::DelaySync => ["Time", "Feedback", "Tone"],
            FxKind::Reverb => ["Size", "Damping", "Pre-delay"],
            FxKind::Tube => ["Drive", "Bias", "Tone"],
        }
    }

    /// The first control's value, unless it's a percentage.
    pub fn show_a(self, a: f32) -> Option<String> {
        match self {
            FxKind::Chorus | FxKind::Flanger | FxKind::Phaser => Some(format!("{:.2} Hz", sweep_hz(a))),
            FxKind::Delay => Some(format!("{:.0} ms", delay_ms(a))),
            FxKind::DelaySync => Some(division(1.0 - a).0.to_owned()),
            _ => None,
        }
    }
}

fn sweep_hz(a: f32) -> f32 {
    0.05 * 200f32.powf(a)
}

fn delay_ms(a: f32) -> f32 {
    20.0 * 100f32.powf(a)
}

fn tone_hz(tone: f32) -> f32 {
    500.0 * 36f32.powf(tone)
}

pub struct Fx {
    sr: f32,
    kind: FxKind,
    delay: [DelayLine; 2],
    /// Moves slowly to the one that is set, which sounds like a tape.
    delay_samples: f32,
    phase: f32,
    tone: [OnePoleLp; 2],
    allpass: [[f32; PHASER_STAGES]; 2],
    feedback: Frame,
    tube: [AdaaTanh; 2],
    tank: [Tank; 2],
}

impl Fx {
    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            kind: FxKind::Off,
            delay: std::array::from_fn(|_| DelayLine::new((sr * MAX_DELAY_SECONDS) as usize)),
            delay_samples: 0.0,
            phase: 0.0,
            tone: Default::default(),
            allpass: Default::default(),
            feedback: [0.0; 2],
            tube: Default::default(),
            tank: [Tank::new(sr, 0), Tank::new(sr, REVERB_SPREAD)],
        }
    }

    pub fn reset(&mut self) {
        self.delay.iter_mut().for_each(DelayLine::reset);
        self.delay_samples = 0.0;
        self.tone = Default::default();
        self.allpass = Default::default();
        self.feedback = [0.0; 2];
        self.tube = Default::default();
        self.tank.iter_mut().for_each(Tank::reset);
    }

    pub fn process(&mut self, kind: FxKind, [mix, a, b, c]: [f32; 4], tempo: f64, buf: &mut [Frame]) {
        if kind != self.kind {
            self.reset();
            self.kind = kind;
        }
        let sr = self.sr;
        let ms = sr / 1000.0;
        let max_delay = sr * MAX_DELAY_SECONDS;
        let delay_samples = match kind {
            FxKind::Off => return,
            FxKind::DelaySync => {
                let mut samples = (division(1.0 - a).1 * 60.0 / tempo) as f32 * sr;
                while samples > max_delay {
                    samples /= 2.0;
                }
                samples
            }
            _ => delay_ms(a) * ms,
        };
        if self.delay_samples == 0.0 {
            self.delay_samples = delay_samples;
        }
        let follow = 1.0 - (-1.0 / (0.1 * sr)).exp();
        let tone = if kind == FxKind::Tube { c } else { c.max(0.05) };
        self.tone.iter_mut().for_each(|lp| lp.set_cutoff(sr, tone_hz(tone)));
        let sweep = sweep_hz(a) / sr;
        let drive = 1.0 + 30.0 * a * a;

        for frame in buf {
            let x = *frame;
            self.phase = (self.phase + sweep).fract();
            // The right channel is a quarter ahead, or as far as the width says.
            let lfo = |ch: usize, width: f32| (TAU * (self.phase + ch as f32 * 0.25 * width)).sin();
            let wet: Frame = match kind {
                FxKind::Off => x,
                FxKind::Chorus => [0, 1].map(|ch| {
                    self.delay[ch].push(x[ch]);
                    let sway = lfo(ch, c * 2.0) * b * 6.0;
                    let read = |center: f32| self.delay[ch].read((center + sway * (center - 14.0) / 5.0) * ms);
                    // Two copies that move in opposite directions.
                    (read(9.0) + read(19.0)) * 0.7
                }),
                FxKind::Flanger => [0, 1].map(|ch| {
                    let y = self.delay[ch].read((0.3 + 3.0 * b * (1.0 + lfo(ch, 1.0))) * ms);
                    self.delay[ch].push(x[ch] + y * c * 0.9);
                    y
                }),
                FxKind::Phaser => [0, 1].map(|ch| {
                    let g = (PI * (900.0 * 2f32.powf(2.5 * b * lfo(ch, 1.0)) / sr).min(0.45)).tan();
                    let a = (g - 1.0) / (g + 1.0);
                    let y = self.allpass[ch].iter_mut().fold(x[ch] + self.feedback[ch] * c * 0.85, |x, s| {
                        let y = a * x + *s;
                        *s = x - a * y;
                        y
                    });
                    self.feedback[ch] = y;
                    y
                }),
                FxKind::Delay | FxKind::DelaySync => {
                    self.delay_samples += (delay_samples - self.delay_samples) * follow;
                    [0, 1].map(|ch| {
                        let y = self.delay[ch].read(self.delay_samples);
                        let feedback = self.tone[ch].process(y) * b * 0.95;
                        self.delay[ch].push(x[ch] + feedback / (1.0 + feedback.abs() * 0.3));
                        y
                    })
                }
                FxKind::Reverb => {
                    self.delay[0].push((x[0] + x[1]) / 2.0);
                    let delayed = self.delay[0].read(1.0 + 150.0 * c * ms);
                    [0, 1].map(|ch| self.tank[ch].process(delayed, a, b))
                }
                // More bias makes it less symmetrical: more even harmonics.
                FxKind::Tube => [0, 1].map(|ch| {
                    let y = self.tube[ch].process(x[ch] * drive + b) - b.tanh();
                    self.tone[ch].process(y / drive.powf(0.6))
                }),
            };
            *frame = [0, 1].map(|ch| x[ch] + (wet[ch] - x[ch]) * mix);
        }
    }
}


/// Shelves at both ends and a bell in between.
pub struct Eq {
    sr: f32,
    bands: [[Biquad; 3]; 2],
}

impl Eq {
    pub fn new(sr: f32) -> Self {
        Self { sr, bands: Default::default() }
    }

    pub fn reset(&mut self) {
        self.bands.iter_mut().flatten().for_each(Biquad::reset);
    }

    pub fn process(&mut self, [low, freq, peak, high]: [f32; 4], buf: &mut [Frame]) {
        let coefs = [
            BiquadCoefs::low_shelf(self.sr, 120.0, low),
            BiquadCoefs::peaking(self.sr, util::f32_midi_note_to_freq(freq), 0.8, peak),
            BiquadCoefs::high_shelf(self.sr, 6000.0, high),
        ];
        for (ch, bands) in self.bands.iter_mut().enumerate() {
            for (band, coefs) in bands.iter_mut().zip(coefs) {
                band.coefs = coefs;
                buf.iter_mut().for_each(|frame| frame[ch] = band.process(frame[ch]));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    fn run(kind: FxKind, controls: [f32; 4], input: impl Fn(usize) -> f32) -> Vec<Frame> {
        let mut fx = Fx::new(SR);
        let mut out: Vec<Frame> = (0..144_000).map(|i| [input(i); 2]).collect();
        out.chunks_mut(32).for_each(|chunk| fx.process(kind, controls, 120.0, chunk));
        out
    }

    #[test]
    fn all_are_heard_and_stay_bounded() {
        let input = |i: usize| 0.8 * (TAU * 110.0 * i as f32 / SR).sin();
        for i in 1..FxKind::variants().len() {
            let kind = FxKind::from_index(i);
            for x in [0.0, 0.5, 1.0] {
                let out = run(kind, [1.0, x, x, x], input);
                let peak = out.iter().flatten().fold(0.0f32, |max, x| max.max(x.abs()));
                assert!(peak > 0.05 && peak < 12.0, "{kind:?} at {x}: {peak}");
                assert!(out.iter().enumerate().any(|(i, y)| (y[0] - input(i)).abs() > 0.05), "{kind:?} at {x}");
            }
            assert!(run(kind, [0.0, 0.5, 0.5, 0.5], input).iter().enumerate().all(|(i, y)| y[0] == input(i)));
        }
    }

    #[test]
    fn delay_times() {
        // An 1/8 at 120 BPM is a quarter of a second.
        let eighth = 1.0 - 10.0 / 15.0;
        let quarter_second = (12.5f32).log(100.0);
        for (kind, a) in [(FxKind::DelaySync, eighth), (FxKind::Delay, quarter_second)] {
            let out = run(kind, [1.0, a, 0.0, 1.0], |i| if i == 0 { 1.0 } else { 0.0 });
            let echo = out.iter().position(|x| x[0] > 0.4).unwrap();
            assert!(echo.abs_diff(12_000) <= 1, "{kind:?}: echo at {echo}");
        }
        assert_eq!(FxKind::DelaySync.show_a(eighth).unwrap(), "1/8");
    }

    #[test]
    fn reverb_is_wide() {
        let out = run(FxKind::Reverb, [1.0, 0.8, 0.3, 0.0], |i| if i == 0 { 1.0 } else { 0.0 });
        assert!(out.iter().any(|[l, r]| (l - r).abs() > 1e-3));
    }
}
