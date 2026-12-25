//! What moves the parameters: envelopes, LFOs and step sequences.

use nih_plug::prelude::*;
use std::f32::consts::{PI, TAU};

use crate::params::{EnvMode, EnvParams, LfoKind, LfoParams};

/// Envelopes end below this level. Decay and release times are the time to get here.
pub const SILENCE: f32 = 0.001;

/// Saved in sessions by ID.
#[derive(Clone, Copy, Debug, Enum, PartialEq)]
pub enum Source {
    #[id = "off"]
    Off,
    #[id = "env1"]
    #[name = "Env 1"]
    Env1,
    #[id = "env2"]
    #[name = "Env 2"]
    Env2,
    #[id = "env3"]
    #[name = "Env 3"]
    Env3,
    #[id = "env4"]
    #[name = "Env 4"]
    Env4,
    #[id = "lfo1"]
    #[name = "LFO 1"]
    Lfo1,
    #[id = "lfo2"]
    #[name = "LFO 2"]
    Lfo2,
    #[id = "lfo3"]
    #[name = "LFO 3"]
    Lfo3,
    #[id = "lfo4"]
    #[name = "LFO 4"]
    Lfo4,
    #[id = "macro1"]
    #[name = "Macro 1"]
    Macro1,
    #[id = "macro2"]
    #[name = "Macro 2"]
    Macro2,
    #[id = "macro3"]
    #[name = "Macro 3"]
    Macro3,
    #[id = "macro4"]
    #[name = "Macro 4"]
    Macro4,
    #[id = "macro5"]
    #[name = "Macro 5"]
    Macro5,
    #[id = "macro6"]
    #[name = "Macro 6"]
    Macro6,
    #[id = "macro7"]
    #[name = "Macro 7"]
    Macro7,
    #[id = "macro8"]
    #[name = "Macro 8"]
    Macro8,
    #[id = "velocity"]
    Velocity,
    /// At 100 %, a cutoff follows the keys exactly.
    #[id = "key"]
    Key,
    #[id = "wheel"]
    Wheel,
    #[id = "pressure"]
    Pressure,
    /// A new value for every note.
    #[id = "random"]
    Random,
}

pub const SOURCES: usize = Source::Random as usize + 1;
/// The value of every source. That of `Off` is 1, to be neutral as `via`.
pub type Sources = [f32; SOURCES];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Stage {
    #[default]
    Done,
    Delay,
    Attack,
    Decay,
    Release,
}

#[derive(Clone, Copy, Default)]
pub struct Envelope {
    stage: Stage,
    pub level: f32,
    /// In this stage.
    ms: f32,
}

impl Envelope {
    fn enter(&mut self, stage: Stage) {
        self.stage = stage;
        self.ms = 0.0;
    }

    /// Starts from the current level.
    pub fn trigger(&mut self) {
        self.enter(Stage::Delay);
    }

    pub fn done(&self) -> bool {
        self.stage == Stage::Done
    }

    pub fn advance(&mut self, p: &EnvParams, ms: f32, held: bool) {
        let mode = p.mode.value();
        if !held && mode != EnvMode::OneShot && self.stage != Stage::Done && self.stage != Stage::Release {
            self.enter(Stage::Release);
        }
        if self.stage == Stage::Delay && self.ms >= p.delay.value() {
            self.enter(Stage::Attack);
        }
        self.ms += ms;
        match self.stage {
            Stage::Done | Stage::Delay => {}
            Stage::Attack => {
                self.level += ms / p.attack.value();
                if self.level >= 1.0 {
                    self.level = 1.0;
                    self.enter(Stage::Decay);
                }
            }
            Stage::Decay => {
                let sustain = p.sustain.value();
                self.level = sustain + (self.level - sustain) * SILENCE.powf(ms / p.decay.value());
                if self.ms >= p.decay.value() {
                    match mode {
                        EnvMode::Gate => {}
                        EnvMode::OneShot => self.enter(Stage::Release),
                        EnvMode::Loop => self.enter(Stage::Attack),
                    }
                }
            }
            Stage::Release => {
                self.level *= SILENCE.powf(ms / p.release.value());
                if self.level < SILENCE {
                    self.level = 0.0;
                    self.enter(Stage::Done);
                }
            }
        }
    }
}

/// Note lengths in quarter notes.
pub const DIVISIONS: [(&str, f64); 16] = [
    ("4/1", 16.0),
    ("2/1", 8.0),
    ("1/1", 4.0),
    ("1/2.", 3.0),
    ("1/2", 2.0),
    ("1/4.", 1.5),
    ("1/2T", 4.0 / 3.0),
    ("1/4", 1.0),
    ("1/8.", 0.75),
    ("1/4T", 2.0 / 3.0),
    ("1/8", 0.5),
    ("1/16.", 0.375),
    ("1/8T", 1.0 / 3.0),
    ("1/16", 0.25),
    ("1/16T", 1.0 / 6.0),
    ("1/32", 0.125),
];

/// The note length that a value from 0 to 1 stands for.
pub fn division(rate: f32) -> (&'static str, f64) {
    DIVISIONS[(rate * (DIVISIONS.len() - 1) as f32).round() as usize]
}

/// The frequency that a value from 0 to 1 stands for: 0.05 to 50 Hz.
pub fn rate_hz(rate: f32) -> f32 {
    0.05 * 1000f32.powf(rate)
}

#[derive(Clone, Copy, Debug, Enum, PartialEq)]
pub enum LfoShape {
    #[id = "sine"]
    Sine,
    #[id = "triangle"]
    Triangle,
    #[id = "fall"]
    Fall,
    #[id = "rise"]
    Rise,
    #[id = "square"]
    Square,
    /// A random level per cycle.
    #[id = "random"]
    Random,
    /// Moves smoothly between random levels.
    #[id = "drift"]
    Drift,
}

/// From -1 to 1, always the same for the same cycle.
fn random_level(cycle: i64) -> f32 {
    let mut x = (cycle as u32).wrapping_mul(0x9E37_79B9) ^ 0x5bd1_e995;
    x = (x ^ (x >> 15)).wrapping_mul(0x85EB_CA6B);
    x = (x ^ (x >> 13)).wrapping_mul(0xC2B2_AE35);
    (x ^ (x >> 16)) as f32 / u32::MAX as f32 * 2.0 - 1.0
}

impl LfoShape {
    fn at(self, pos: f64) -> f32 {
        let cycle = pos.floor() as i64;
        let t = pos.rem_euclid(1.0) as f32;
        match self {
            LfoShape::Sine => (TAU * t).sin(),
            LfoShape::Triangle => 1.0 - 4.0 * ((t + 0.25).fract() - 0.5).abs(),
            LfoShape::Fall => 1.0 - 2.0 * t,
            LfoShape::Rise => 2.0 * t - 1.0,
            LfoShape::Square => if t < 0.5 { 1.0 } else { -1.0 },
            LfoShape::Random => random_level(cycle),
            LfoShape::Drift => {
                let (from, to) = (random_level(cycle), random_level(cycle + 1));
                from + (to - from) * (0.5 - 0.5 * (PI * t).cos())
            }
        }
    }
}

/// What happens during a step.
#[derive(Clone, Copy, Debug, Enum, PartialEq)]
pub enum StepShape {
    #[id = "hold"]
    Hold,
    #[id = "fall"]
    Fall,
    #[id = "rise"]
    Rise,
    #[id = "bump"]
    Bump,
    /// On for half of the step.
    #[id = "half"]
    Half,
    #[id = "double"]
    Double,
    #[id = "triple"]
    Triple,
}

impl StepShape {
    pub fn at(self, t: f32) -> f32 {
        match self {
            StepShape::Hold => 1.0,
            StepShape::Fall => 1.0 - t,
            StepShape::Rise => t,
            StepShape::Bump => (PI * t).sin(),
            StepShape::Half => if t < 0.5 { 1.0 } else { 0.0 },
            StepShape::Double => 1.0 - (t * 2.0).fract(),
            StepShape::Triple => 1.0 - (t * 3.0).fract(),
        }
    }
}

impl LfoParams {
    /// How many cycles (or steps) it does in a second.
    pub fn speed(&self, rate: f32, tempo: f64) -> f64 {
        if self.sync.value() { tempo / 60.0 / division(rate).1 } else { rate_hz(rate) as f64 }
    }

    /// The level after `pos` cycles (or steps): -1 to 1, or 0 to 1 for steps.
    pub fn at(&self, pos: f64, morph: f32) -> f32 {
        match self.kind.value() {
            LfoKind::Lfo => {
                let pos = pos + self.phase.value() as f64;
                let (a, b) = (self.shape_a.value().at(pos), self.shape_b.value().at(pos));
                a + (b - a) * morph
            }
            LfoKind::Steps => {
                let length = self.length.value() as usize;
                let i = (pos.floor() as i64).rem_euclid(length as i64) as usize;
                let t = pos.rem_euclid(1.0) as f32;
                let (from, to) = (self.steps[(i + length - 1) % length].level.value(), self.steps[i].level.value());
                let glide = self.glide.value();
                let level = if t < glide { from + (to - from) * t / glide } else { to };
                level * self.steps[i].shape.value().at(t)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::SynthParams;

    #[test]
    fn envelope_follows_its_times() {
        let p = &SynthParams::default().env[3];
        let mut env = Envelope::default();
        env.trigger();
        env.advance(p, 1.0, true);
        assert!((env.level - 0.5).abs() < 1e-3, "attack takes 2 ms: {}", env.level);
        (0..2000).for_each(|_| env.advance(p, 1.0, true));
        assert!((env.level - 0.8).abs() < 1e-3, "sustain: {}", env.level);
        (0..100).for_each(|_| env.advance(p, 1.0, false));
        assert!(!env.done() && env.level < 0.1);
        (0..100).for_each(|_| env.advance(p, 1.0, false));
        assert!(env.done() && env.level == 0.0);
    }

    #[test]
    fn envelope_modes() {
        for (mode, held, rises, ends) in [
            (EnvMode::Gate, true, 1, false),
            (EnvMode::OneShot, false, 1, true),
            (EnvMode::Loop, true, 4, false),
        ] {
            let mut params = SynthParams::default();
            params.env[0].mode = EnumParam::new("", mode);
            let mut env = Envelope::default();
            env.trigger();
            // Attack and decay take 802 ms.
            let levels: Vec<f32> = (0..3000).map(|_| {
                env.advance(&params.env[0], 1.0, held);
                env.level
            }).collect();
            let peaks = levels.iter().filter(|&&x| x == 1.0).count();
            assert_eq!((peaks, env.done()), (rises, ends), "{mode:?}");
        }
    }

    #[test]
    fn lfo_shapes_stay_in_range() {
        for i in 0..LfoShape::variants().len() {
            let shape = LfoShape::from_index(i);
            let levels: Vec<f32> = (-1000..10_000).map(|i| shape.at(i as f64 / 100.0)).collect();
            assert!(levels.iter().all(|x| x.abs() <= 1.0), "{shape:?}");
            assert!(levels.iter().any(|x| *x > 0.8) && levels.iter().any(|x| *x < -0.8), "{shape:?}");
        }
    }

    #[test]
    fn steps_play_in_order_and_glide() {
        let mut params = SynthParams::default();
        let lfo = &mut params.lfo[2];
        lfo.length = IntParam::new("", 3, IntRange::Linear { min: 1, max: 16 });
        for (step, level) in lfo.steps.iter_mut().zip([0.2, 0.4, 0.9]) {
            step.level = FloatParam::new("", level, FloatRange::Linear { min: 0.0, max: 1.0 });
        }
        for (pos, level) in [(0.5, 0.2), (1.5, 0.4), (2.5, 0.9), (3.5, 0.2), (-0.5, 0.9)] {
            assert_eq!(lfo.at(pos, 0.0), level);
        }
        lfo.glide = FloatParam::new("", 1.0, FloatRange::Linear { min: 0.0, max: 1.0 });
        assert!((lfo.at(1.5, 0.0) - 0.3).abs() < 1e-6);
        lfo.steps[1].shape = EnumParam::new("", StepShape::Fall);
        assert!((lfo.at(1.5, 0.0) - 0.15).abs() < 1e-6);
    }

    #[test]
    fn synced_speed_is_a_note_length() {
        let lfo = &SynthParams::default().lfo[2];
        // 16ths at 120 BPM.
        assert_eq!(lfo.speed(lfo.rate.value(), 120.0), 8.0);
    }
}
