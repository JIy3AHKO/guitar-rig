//! Doom fuzz in the style of the Super-Fuzz / FZ-2 family.
//!
//! Signal flow: low cut shelf -> fuzz gain -> tanh -> partial full-wave rectifier
//! (octave up) -> DC blocker -> tanh -> sub HPF -> mid scoop -> bass / treble
//! shelves -> fizz LPF -> level.
//!
//! The lows are cut before clipping and restored after it. Otherwise they
//! dominate the clippers, which turns palm mutes into a muddy drone.

use nih_plug::prelude::*;
use pedal::egui::{Color32, Ui};
use pedal::filters::{Biquad, BiquadCoefs};
use pedal::params::{gain_param, percent_param};
use pedal::shaper::AdaaTanh;
use pedal::widgets::knob;
use pedal::{Effect, Pedal};

/// 0 = no octave, 1 = octave only.
const OCTAVE: f32 = 0.25;
/// Gain into the second clipper, which squares off the rectified signal.
const CLIP_GAIN: f32 = 3.0;

#[derive(Params)]
pub struct FuzzParams {
    #[id = "fuzz"]
    fuzz: FloatParam,
    #[id = "bass"]
    bass: FloatParam,
    #[id = "treble"]
    treble: FloatParam,
    #[id = "level"]
    level: FloatParam,
}

impl Default for FuzzParams {
    fn default() -> Self {
        Self {
            fuzz: percent_param("Fuzz", 0.7, 1.0),
            bass: percent_param("Bass", 0.5, 1.0),
            treble: percent_param("Treble", 0.5, 1.0),
            level: gain_param("Level", -15.0, -30.0, 12.0),
        }
    }
}

/// Blends the signal with its absolute value, anti-aliased like [`AdaaTanh`].
#[derive(Default)]
struct Rectifier {
    x1: f32,
}

impl Rectifier {
    fn process(&mut self, x: f32) -> f32 {
        let (a, b) = (self.x1, x);
        self.x1 = x;
        let mid = 0.5 * (a + b);
        // Mean of |x| over the segment; only differs from |mid| across zero.
        let rectified = if a * b < 0.0 { 0.5 * (a * a + b * b) / (b - a).abs() } else { mid.abs() };
        mid + (rectified - mid) * OCTAVE
    }
}

pub struct Fuzz {
    sr: f32,
    low_cut: Biquad,
    preamp: AdaaTanh,
    rectifier: Rectifier,
    dc_block: Biquad,
    clipper: AdaaTanh,
    sub_cut: Biquad,
    scoop: Biquad,
    bass: Biquad,
    treble: Biquad,
    fizz: Biquad,
    last_tone: (f32, f32),
}

impl Effect for Fuzz {
    type Params = FuzzParams;

    const NAME: &'static str = "pedanT Fuzz";
    const CLAP_ID: &'static str = "com.andrewluzan.pedant.fuzz";
    const VST3_ID: [u8; 16] = *b"pedanTFuzz______";
    const CLAP_FEATURE: ClapFeature = ClapFeature::Distortion;
    const VST3_CATEGORY: Vst3SubCategory = Vst3SubCategory::Distortion;
    const ACCENT: Color32 = Color32::from_rgb(124, 160, 52);
    const WINDOW_WIDTH: u32 = 390;

    fn new(_: &FuzzParams) -> Self {
        Self {
            sr: 48_000.0,
            low_cut: Biquad::default(),
            preamp: AdaaTanh::default(),
            rectifier: Rectifier::default(),
            dc_block: Biquad::default(),
            clipper: AdaaTanh::default(),
            sub_cut: Biquad::default(),
            scoop: Biquad::default(),
            bass: Biquad::default(),
            treble: Biquad::default(),
            fizz: Biquad::default(),
            last_tone: (-1.0, -1.0),
        }
    }

    fn prepare(&mut self, sr: f32) {
        self.sr = sr;
        self.low_cut.coefs = BiquadCoefs::low_shelf(sr, 500.0, -10.0);
        self.dc_block.coefs = BiquadCoefs::highpass(sr, 20.0, 0.707);
        // Also removes the DC left by clipping the asymmetric rectified wave.
        self.sub_cut.coefs = BiquadCoefs::highpass(sr, 50.0, 0.707);
        self.scoop.coefs = BiquadCoefs::peaking(sr, 800.0, 0.9, -7.0);
        self.fizz.coefs = BiquadCoefs::lowpass(sr, 6500.0, 0.707);
        self.last_tone = (-1.0, -1.0);
        self.reset();
    }

    fn reset(&mut self) {
        self.low_cut.reset();
        self.preamp.reset();
        self.rectifier = Rectifier::default();
        self.dc_block.reset();
        self.clipper.reset();
        self.sub_cut.reset();
        self.scoop.reset();
        self.bass.reset();
        self.treble.reset();
        self.fizz.reset();
    }

    fn process(&mut self, p: &FuzzParams, buf: &mut [f32]) {
        let n = buf.len() as u32;
        let tone = (p.bass.smoothed.next_step(n), p.treble.smoothed.next_step(n));
        if tone != self.last_tone {
            // +/- 12 dB around the pedal's own boosts.
            self.bass.coefs = BiquadCoefs::low_shelf(self.sr, 140.0, 7.0 + (tone.0 - 0.5) * 24.0);
            self.treble.coefs = BiquadCoefs::high_shelf(self.sr, 1600.0, 11.0 + (tone.1 - 0.5) * 24.0);
            self.last_tone = tone;
        }

        for s in buf.iter_mut() {
            let gain = util::db_to_gain(18.0 + p.fuzz.smoothed.next() * 34.0);
            let level = p.level.smoothed.next();

            let mut x = self.low_cut.process(*s);
            x = self.preamp.process(x * gain);
            x = self.rectifier.process(x);
            x = self.dc_block.process(x);
            x = self.clipper.process(x * CLIP_GAIN);
            x = self.sub_cut.process(x);
            x = self.scoop.process(x);
            x = self.bass.process(x);
            x = self.treble.process(x);
            x = self.fizz.process(x);
            *s = x * level;
        }
    }

    fn panel(ui: &mut Ui, setter: &ParamSetter, p: &FuzzParams) {
        ui.horizontal(|ui| {
            for param in [&p.fuzz, &p.bass, &p.treble, &p.level] {
                knob(ui, setter, param, 72.0, Self::ACCENT);
            }
        });
    }
}

nih_export_clap!(Pedal<Fuzz>);
nih_export_vst3!(Pedal<Fuzz>);

#[cfg(test)]
mod tests {
    use super::*;
    use pedal::testing;

    #[test]
    fn stays_bounded_at_extreme_settings() {
        let p = testing::params::<Fuzz>();
        p.fuzz.smoothed.reset(1.0);
        p.bass.smoothed.reset(1.0);
        p.treble.smoothed.reset(1.0);
        testing::assert_bounded::<Fuzz>(&p, 8.0);
    }

    #[test]
    fn output_has_no_dc() {
        // 100 Hz sine; average over whole periods once settled.
        let input: Vec<f32> = (0..48_000).map(|i| 0.03 * (i as f32 * std::f32::consts::TAU / 480.0).sin()).collect();
        let out = testing::run::<Fuzz>(&testing::params::<Fuzz>(), &input);
        let mean = out[24_000..].iter().sum::<f32>() / 24_000.0;
        assert!(mean.abs() < 1.0e-3, "DC offset {mean}");
    }
}
