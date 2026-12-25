//! Overdrive / distortion pedal.
//!
//! Signal flow: tighten HPF -> mid "hump" pre-emphasis -> drive gain ->
//! asymmetric ADAA tanh clipper -> DC blocker -> fizz LPF -> tone LPF -> level.

use nih_plug::prelude::*;
use pedal::egui::{Color32, Ui};
use pedal::filters::{Biquad, BiquadCoefs};
use pedal::params::{gain_param, percent_param};
use pedal::shaper::AdaaTanh;
use pedal::widgets::knob;
use pedal::{Effect, Pedal};

#[derive(Params)]
pub struct DistortionParams {
    #[id = "drive"]
    drive: FloatParam,
    #[id = "tone"]
    tone: FloatParam,
    #[id = "level"]
    level: FloatParam,
}

impl Default for DistortionParams {
    fn default() -> Self {
        Self {
            drive: percent_param("Drive", 0.5, 1.0),
            tone: percent_param("Tone", 0.5, 1.0),
            level: gain_param("Level", -6.0, -30.0, 12.0),
        }
    }
}

const BIAS: f32 = 0.2;

pub struct Distortion {
    sr: f32,
    tighten: Biquad,
    hump: Biquad,
    clipper: AdaaTanh,
    dc_block: Biquad,
    fizz: Biquad,
    tone: Biquad,
    last_tone: f32,
    bias_offset: f32,
}

impl Effect for Distortion {
    type Params = DistortionParams;

    const NAME: &'static str = "pedanT Distortion";
    const CLAP_ID: &'static str = "com.andrewluzan.pedant.distortion";
    const VST3_ID: [u8; 16] = *b"pedanTDistortion";
    const CLAP_FEATURE: ClapFeature = ClapFeature::Distortion;
    const VST3_CATEGORY: Vst3SubCategory = Vst3SubCategory::Distortion;
    const ACCENT: Color32 = Color32::from_rgb(222, 112, 32);
    const WINDOW_WIDTH: u32 = 350;

    fn new(_: &DistortionParams) -> Self {
        Self {
            sr: 48_000.0,
            tighten: Biquad::default(),
            hump: Biquad::default(),
            clipper: AdaaTanh::default(),
            dc_block: Biquad::default(),
            fizz: Biquad::default(),
            tone: Biquad::default(),
            last_tone: -1.0,
            bias_offset: BIAS.tanh(),
        }
    }

    fn prepare(&mut self, sr: f32) {
        self.sr = sr;
        self.tighten.coefs = BiquadCoefs::highpass(sr, 140.0, 0.707);
        self.hump.coefs = BiquadCoefs::peaking(sr, 800.0, 0.8, 7.0);
        self.dc_block.coefs = BiquadCoefs::highpass(sr, 20.0, 0.707);
        self.fizz.coefs = BiquadCoefs::lowpass(sr, 7500.0, 0.707);
        self.last_tone = -1.0;
        self.reset();
    }

    fn reset(&mut self) {
        self.tighten.reset();
        self.hump.reset();
        self.clipper.reset();
        self.dc_block.reset();
        self.fizz.reset();
        self.tone.reset();
    }

    fn process(&mut self, p: &DistortionParams, buf: &mut [f32]) {
        let n = buf.len() as u32;
        let tone = p.tone.smoothed.next_step(n);
        if (tone - self.last_tone).abs() > 1.0e-4 {
            // Exponential sweep 700 Hz .. 9 kHz.
            let freq = 700.0 * (9000.0f32 / 700.0).powf(tone);
            self.tone.coefs = BiquadCoefs::lowpass(self.sr, freq, 0.6);
            self.last_tone = tone;
        }

        for s in buf.iter_mut() {
            let drive = p.drive.smoothed.next();
            let level = p.level.smoothed.next();
            // 0 .. 48 dB of drive with a perceptually even taper.
            let gain = util::db_to_gain(6.0 + drive * 42.0);

            let mut x = self.tighten.process(*s);
            x = self.hump.process(x);
            x = self.clipper.process(x * gain + BIAS) - self.bias_offset;
            x = self.dc_block.process(x);
            x = self.fizz.process(x);
            x = self.tone.process(x);
            *s = x * level;
        }
    }

    fn panel(ui: &mut Ui, setter: &ParamSetter, p: &DistortionParams) {
        ui.horizontal(|ui| {
            for param in [&p.drive, &p.tone, &p.level] {
                knob(ui, setter, param, 72.0, Self::ACCENT);
            }
        });
    }
}

nih_export_clap!(Pedal<Distortion>);
nih_export_vst3!(Pedal<Distortion>);

#[cfg(test)]
mod tests {
    use super::*;
    use pedal::testing;

    #[test]
    fn stays_bounded_at_extreme_settings() {
        let p = testing::params::<Distortion>();
        p.drive.smoothed.reset(1.0);
        testing::assert_bounded::<Distortion>(&p, 4.0);
    }
}
