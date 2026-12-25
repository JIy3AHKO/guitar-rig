//! Freeverb-style algorithmic reverb (8 damped combs + 4 allpasses) with
//! pre-delay and wet-signal band limiting tuned for guitar.

use nih_plug::prelude::*;
use pedal::egui::{Color32, Ui};
use pedal::filters::{Biquad, BiquadCoefs};
use pedal::params::percent_param;
use pedal::reverb::Tank;
use pedal::widgets::knob;
use pedal::{Effect, Pedal};

#[derive(Params)]
pub struct ReverbParams {
    #[id = "size"]
    size: FloatParam,
    #[id = "damping"]
    damping: FloatParam,
    #[id = "predelay"]
    predelay_ms: FloatParam,
    #[id = "mix"]
    mix: FloatParam,
}

impl Default for ReverbParams {
    fn default() -> Self {
        Self {
            size: percent_param("Size", 0.6, 1.0),
            damping: percent_param("Damping", 0.4, 1.0),
            predelay_ms: FloatParam::new("Pre-delay", 15.0, FloatRange::Linear { min: 0.0, max: 150.0 })
                .with_unit(" ms")
                .with_value_to_string(formatters::v2s_f32_rounded(0)),
            mix: percent_param("Mix", 0.25, 1.0),
        }
    }
}

const MAX_PREDELAY_SECONDS: f32 = 0.16;

pub struct Reverb {
    sr: f32,
    tank: Tank,
    predelay: Vec<f32>,
    pre_idx: usize,
    wet_hpf: Biquad,
    wet_lpf: Biquad,
}

impl Effect for Reverb {
    type Params = ReverbParams;

    const NAME: &'static str = "pedanT Reverb";
    const CLAP_ID: &'static str = "com.andrewluzan.pedant.reverb";
    const VST3_ID: [u8; 16] = *b"pedanTReverb____";
    const CLAP_FEATURE: ClapFeature = ClapFeature::Reverb;
    const VST3_CATEGORY: Vst3SubCategory = Vst3SubCategory::Reverb;
    const ACCENT: Color32 = Color32::from_rgb(126, 74, 176);
    const WINDOW_WIDTH: u32 = 390;

    fn new(_: &ReverbParams) -> Self {
        Self {
            sr: 48_000.0,
            tank: Tank::default(),
            predelay: Vec::new(),
            pre_idx: 0,
            wet_hpf: Biquad::default(),
            wet_lpf: Biquad::default(),
        }
    }

    fn prepare(&mut self, sr: f32) {
        self.sr = sr;
        self.tank = Tank::new(sr, 0);
        self.predelay = vec![0.0; (sr * MAX_PREDELAY_SECONDS) as usize + 2];
        self.wet_hpf.coefs = BiquadCoefs::highpass(sr, 180.0, 0.707);
        self.wet_lpf.coefs = BiquadCoefs::lowpass(sr, 7000.0, 0.707);
        self.reset();
    }

    fn reset(&mut self) {
        self.tank.reset();
        self.predelay.iter_mut().for_each(|s| *s = 0.0);
        self.pre_idx = 0;
        self.wet_hpf.reset();
        self.wet_lpf.reset();
    }

    fn process(&mut self, p: &ReverbParams, buf: &mut [f32]) {
        if self.predelay.is_empty() {
            return;
        }
        let n = buf.len() as u32;
        let size = p.size.smoothed.next_step(n);
        let damping = p.damping.smoothed.next_step(n);

        let pre_len = self.predelay.len();
        let pre_samples =
            ((p.predelay_ms.value() * 0.001 * self.sr) as usize).min(pre_len - 1);

        for s in buf.iter_mut() {
            let mix = p.mix.smoothed.next();
            let dry = *s;

            // Pre-delay line.
            self.predelay[self.pre_idx] = dry;
            let read = (self.pre_idx + pre_len - pre_samples) % pre_len;
            let delayed = self.predelay[read];
            self.pre_idx = (self.pre_idx + 1) % pre_len;

            let wet = self.tank.process(self.wet_hpf.process(delayed), size, damping);
            let wet = self.wet_lpf.process(wet);

            *s = dry * (1.0 - mix * 0.5) + wet * mix;
        }
    }

    fn panel(ui: &mut Ui, setter: &ParamSetter, p: &ReverbParams) {
        ui.horizontal(|ui| {
            for param in [&p.size, &p.damping, &p.predelay_ms, &p.mix] {
                knob(ui, setter, param, 72.0, Self::ACCENT);
            }
        });
    }
}

nih_export_clap!(Pedal<Reverb>);
nih_export_vst3!(Pedal<Reverb>);

#[cfg(test)]
mod tests {
    use super::*;
    use pedal::testing;

    #[test]
    fn stays_bounded_at_extreme_settings() {
        let p = testing::params::<Reverb>();
        p.size.smoothed.reset(1.0);
        testing::assert_bounded::<Reverb>(&p, 8.0);
    }
}
