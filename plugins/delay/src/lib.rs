//! Analog-flavoured digital delay: interpolated read, filtered & softly
//! saturated feedback path, dry/wet mix.

use nih_plug::prelude::*;
use pedal::egui::{Color32, Ui};
use pedal::filters::{undenormal, Biquad, BiquadCoefs, OnePoleLp};
use pedal::params::percent_param;
use pedal::widgets::knob;
use pedal::{Effect, Pedal};

#[derive(Params)]
pub struct DelayParams {
    #[id = "time"]
    time_ms: FloatParam,
    #[id = "feedback"]
    feedback: FloatParam,
    #[id = "tone"]
    tone: FloatParam,
    #[id = "mix"]
    mix: FloatParam,
}

impl Default for DelayParams {
    fn default() -> Self {
        Self {
            time_ms: FloatParam::new(
                "Time",
                380.0,
                FloatRange::Skewed { min: 20.0, max: 2000.0, factor: FloatRange::skew_factor(-1.0) },
            )
            // Slow smoothing gives a natural "tape" pitch bend when the time changes.
            .with_smoother(SmoothingStyle::Linear(150.0))
            .with_unit(" ms")
            .with_value_to_string(formatters::v2s_f32_rounded(0)),
            feedback: percent_param("Feedback", 0.35, 0.95),
            tone: percent_param("Tone", 0.6, 1.0),
            mix: percent_param("Mix", 0.3, 1.0),
        }
    }
}

const MAX_DELAY_SECONDS: f32 = 2.1;

pub struct Delay {
    sr: f32,
    buffer: Vec<f32>,
    write: usize,
    tone_lp: OnePoleLp,
    low_cut: Biquad,
    last_tone: f32,
}

impl Delay {
    #[inline]
    fn read(&self, delay_samples: f32) -> f32 {
        let len = self.buffer.len();
        let pos = self.write as f32 - delay_samples;
        let pos = if pos < 0.0 { pos + len as f32 } else { pos };
        let i0 = pos as usize % len;
        let i1 = (i0 + 1) % len;
        let frac = pos - pos.floor();
        self.buffer[i0] + (self.buffer[i1] - self.buffer[i0]) * frac
    }
}

impl Effect for Delay {
    type Params = DelayParams;

    const NAME: &'static str = "pedanT Delay";
    const CLAP_ID: &'static str = "com.andrewluzan.pedant.delay";
    const VST3_ID: [u8; 16] = *b"pedanTDelay_____";
    const CLAP_FEATURE: ClapFeature = ClapFeature::Delay;
    const VST3_CATEGORY: Vst3SubCategory = Vst3SubCategory::Delay;
    const ACCENT: Color32 = Color32::from_rgb(48, 98, 190);
    const WINDOW_WIDTH: u32 = 390;

    fn new(_: &DelayParams) -> Self {
        Self {
            sr: 48_000.0,
            buffer: Vec::new(),
            write: 0,
            tone_lp: OnePoleLp::default(),
            low_cut: Biquad::default(),
            last_tone: -1.0,
        }
    }

    fn prepare(&mut self, sr: f32) {
        self.sr = sr;
        let len = (sr * MAX_DELAY_SECONDS) as usize + 4;
        self.buffer = vec![0.0; len];
        self.low_cut.coefs = BiquadCoefs::highpass(sr, 90.0, 0.707);
        self.last_tone = -1.0;
        self.reset();
    }

    fn reset(&mut self) {
        self.buffer.iter_mut().for_each(|s| *s = 0.0);
        self.write = 0;
        self.tone_lp.reset();
        self.low_cut.reset();
    }

    fn process(&mut self, p: &DelayParams, buf: &mut [f32]) {
        if self.buffer.is_empty() {
            return;
        }
        let tone = p.tone.smoothed.next_step(buf.len() as u32);
        if (tone - self.last_tone).abs() > 1.0e-4 {
            let freq = 1200.0 * (12_000.0f32 / 1200.0).powf(tone);
            self.tone_lp.set_cutoff(self.sr, freq);
            self.last_tone = tone;
        }
        let max_delay = (self.buffer.len() - 3) as f32;

        for s in buf.iter_mut() {
            let time_ms = p.time_ms.smoothed.next();
            let feedback = p.feedback.smoothed.next();
            let mix = p.mix.smoothed.next();

            let delay_samples = (time_ms * 0.001 * self.sr).clamp(1.0, max_delay);
            let wet = self.read(delay_samples);

            // Feedback path: darken, remove mud, and saturate softly so high
            // feedback settings stay musical instead of exploding.
            let fb = self.low_cut.process(self.tone_lp.process(wet)) * feedback;
            let fb = fb / (1.0 + fb.abs() * 0.3);

            let dry = *s;
            self.buffer[self.write] = undenormal(dry + fb);
            self.write = (self.write + 1) % self.buffer.len();

            *s = dry * (1.0 - mix * 0.5) + wet * mix;
        }
    }

    fn panel(ui: &mut Ui, setter: &ParamSetter, p: &DelayParams) {
        ui.horizontal(|ui| {
            for param in [&p.time_ms, &p.feedback, &p.tone, &p.mix] {
                knob(ui, setter, param, 72.0, Self::ACCENT);
            }
        });
    }
}

nih_export_clap!(Pedal<Delay>);
nih_export_vst3!(Pedal<Delay>);

#[cfg(test)]
mod tests {
    use super::*;
    use pedal::testing;

    #[test]
    fn stays_bounded_at_extreme_settings() {
        let p = testing::params::<Delay>();
        p.feedback.smoothed.reset(0.95);
        testing::assert_bounded::<Delay>(&p, 8.0);
    }

    #[test]
    fn echoes_at_set_time() {
        let p = testing::params::<Delay>();
        p.time_ms.smoothed.reset(250.0);
        p.mix.smoothed.reset(1.0);
        p.feedback.smoothed.reset(0.0);

        let mut input = vec![0.0; testing::SR as usize];
        input[0] = 1.0;
        let out = testing::run::<Delay>(&p, &input);
        let echo_at = out.iter().enumerate().skip(10).max_by(|a, b| a.1.abs().total_cmp(&b.1.abs())).unwrap().0;
        let expected = (0.25 * testing::SR) as usize;
        assert!(echo_at.abs_diff(expected) <= 1, "echo at {echo_at}, expected {expected}");
    }
}
