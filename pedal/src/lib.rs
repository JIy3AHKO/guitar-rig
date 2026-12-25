//! What all the plugins share: [`Pedal`] turns an [`Effect`] into a complete
//! VST3 / CLAP plugin with an on/off switch and a window.

use nih_plug::prelude::*;
use nih_plug_egui::egui::{Color32, Frame, RichText, Ui};
use nih_plug_egui::{create_egui_editor, EguiState};
use std::num::NonZeroU32;
use std::sync::Arc;

pub mod analyzer;
pub mod filters;
pub mod graph;
pub mod params;
pub mod pitch;
pub mod presets;
pub mod reverb;
pub mod shaper;
pub mod testing;
pub mod theme;
pub mod widgets;

pub use nih_plug_egui::egui;
use presets::Presets;

/// Processing happens in sub-blocks of at most this many samples so that
/// filter coefficients can follow smoothed parameters without per-sample cost.
const BLOCK: usize = 64;
/// On/off crossfade time.
const FADE_SECONDS: f32 = 0.012;
const BG: Color32 = Color32::from_rgb(32, 32, 39);

/// A guitar effect. Parameter and plugin IDs are part of saved sessions
/// and automation, so they must never change once released.
pub trait Effect: Send + 'static {
    type Params: Params + Default;

    const NAME: &'static str;
    const CLAP_ID: &'static str;
    const VST3_ID: [u8; 16];
    const CLAP_FEATURE: ClapFeature;
    const VST3_CATEGORY: Vst3SubCategory;
    const ACCENT: Color32;
    const WINDOW_WIDTH: u32;
    const WINDOW_HEIGHT: u32 = 230;

    fn new(params: &Self::Params) -> Self;
    /// Set the sample rate and clear all state. The only place that may allocate.
    fn prepare(&mut self, sr: f32);
    fn reset(&mut self);
    fn process(&mut self, params: &Self::Params, buf: &mut [f32]);
    /// Guitar is mono: unless overridden, the channels are averaged and both get
    /// the result.
    fn process_stereo(&mut self, params: &Self::Params, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right.iter()) {
            *l = (*l + *r) / 2.0;
        }
        self.process(params, left);
        right.copy_from_slice(left);
    }
    /// Whether the output is heard. If not, the input passes through untouched.
    fn audible(_params: &Self::Params) -> bool {
        true
    }
    /// Draw the controls.
    fn panel(ui: &mut Ui, setter: &ParamSetter, params: &Self::Params);
}

#[derive(Params)]
struct PedalParams<P: Params> {
    editor_state: Arc<EguiState>,
    #[id = "on"]
    enabled: BoolParam,
    #[nested]
    effect: P,
}

pub struct Pedal<E: Effect> {
    params: Arc<PedalParams<E::Params>>,
    effect: E,
    /// How much of the effect is heard, ramped so that switching doesn't click.
    mix: f32,
    mix_step: f32,
}

impl<E: Effect> Default for Pedal<E> {
    fn default() -> Self {
        let params = Arc::new(PedalParams {
            editor_state: EguiState::from_size(E::WINDOW_WIDTH, E::WINDOW_HEIGHT),
            enabled: BoolParam::new("On", true),
            effect: E::Params::default(),
        });
        Self { effect: E::new(&params.effect), params, mix: 0.0, mix_step: 1.0 }
    }
}

impl<E: Effect> Pedal<E> {
    fn target_mix(&self) -> f32 {
        if self.params.enabled.value() && E::audible(&self.params.effect) { 1.0 } else { 0.0 }
    }

    fn prepare(&mut self, sr: f32) {
        self.mix_step = 1.0 / (FADE_SECONDS * sr);
        self.effect.prepare(sr);
    }

    fn run(&mut self, channels: &mut [&mut [f32]]) {
        let enabled = self.params.enabled.value();
        let target = self.target_mix();
        let num_samples = channels.first().map_or(0, |ch| ch.len());

        for start in (0..num_samples).step_by(BLOCK) {
            if !enabled && self.mix == 0.0 {
                return;
            }

            let len = BLOCK.min(num_samples - start);
            let mut wet = [[0.0f32; BLOCK]; 2];
            for (wet, ch) in wet.iter_mut().zip(channels.iter()) {
                wet[..len].copy_from_slice(&ch[start..start + len]);
            }
            let [left, right] = &mut wet;
            if channels.len() == 2 {
                self.effect.process_stereo(&self.params.effect, &mut left[..len], &mut right[..len]);
            } else {
                self.effect.process(&self.params.effect, &mut left[..len]);
            }

            for i in 0..len {
                self.mix = if target > self.mix {
                    (self.mix + self.mix_step).min(target)
                } else {
                    (self.mix - self.mix_step).max(target)
                };
                for (ch, wet) in channels.iter_mut().zip(&wet) {
                    let y = ch[start + i] * (1.0 - self.mix) + wet[i] * self.mix;
                    // Guard against NaN/inf ever reaching the host.
                    ch[start + i] = if y.is_finite() { y } else { 0.0 };
                }
            }

            if !enabled && self.mix == 0.0 {
                // Switched off: clear state so it starts fresh when re-enabled.
                self.effect.reset();
            }
        }
    }
}

const fn layout(channels: u32) -> AudioIOLayout {
    AudioIOLayout {
        main_input_channels: NonZeroU32::new(channels),
        main_output_channels: NonZeroU32::new(channels),
        ..AudioIOLayout::const_default()
    }
}

impl<E: Effect> Plugin for Pedal<E> {
    const NAME: &'static str = E::NAME;
    const VENDOR: &'static str = "Andrew Luzan";
    const URL: &'static str = "";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[layout(2), layout(1)];

    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        let params = self.params.clone();
        create_egui_editor(
            params.editor_state.clone(),
            Presets::new(E::NAME, &[]),
            |ctx, _| ctx.set_visuals(egui::Visuals::dark()),
            move |ctx, setter, presets| {
                // Automation and the tuner change what is shown: keep repainting.
                ctx.request_repaint();
                egui::CentralPanel::default()
                    .frame(Frame::new().fill(BG).inner_margin(16.0))
                    .show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(E::NAME).size(18.0).strong().color(E::ACCENT));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                widgets::toggle(ui, setter, &params.enabled, "On", E::ACCENT);
                                presets.menu(ui, setter, &params.effect);
                            });
                        });
                        ui.add_space(10.0);
                        if !params.enabled.value() {
                            ui.set_opacity(0.4);
                        }
                        E::panel(ui, setter, &params.effect);
                    });
            },
        )
    }

    fn initialize(
        &mut self,
        _layout: &AudioIOLayout,
        buffer_config: &BufferConfig,
        _context: &mut impl InitContext<Self>,
    ) -> bool {
        self.prepare(buffer_config.sample_rate);
        true
    }

    fn reset(&mut self) {
        self.effect.reset();
        self.mix = self.target_mix();
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        _aux: &mut AuxiliaryBuffers,
        _context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        self.run(buffer.as_slice());
        ProcessStatus::Normal
    }
}

impl<E: Effect> ClapPlugin for Pedal<E> {
    const CLAP_ID: &'static str = E::CLAP_ID;
    const CLAP_DESCRIPTION: Option<&'static str> = None;
    const CLAP_MANUAL_URL: Option<&'static str> = None;
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] =
        &[ClapFeature::AudioEffect, E::CLAP_FEATURE, ClapFeature::Stereo, ClapFeature::Mono];
}

impl<E: Effect> Vst3Plugin for Pedal<E> {
    const VST3_CLASS_ID: [u8; 16] = E::VST3_ID;
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx, E::VST3_CATEGORY];
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Inverts the signal; silent (but running) when `audible` is off.
    struct Invert;

    #[derive(Params)]
    struct InvertParams {
        #[id = "audible"]
        audible: BoolParam,
    }

    impl Default for InvertParams {
        fn default() -> Self {
            Self { audible: BoolParam::new("Audible", true) }
        }
    }

    impl Effect for Invert {
        type Params = InvertParams;
        const NAME: &'static str = "Invert";
        const CLAP_ID: &'static str = "test.invert";
        const VST3_ID: [u8; 16] = [0; 16];
        const CLAP_FEATURE: ClapFeature = ClapFeature::Utility;
        const VST3_CATEGORY: Vst3SubCategory = Vst3SubCategory::Tools;
        const ACCENT: Color32 = Color32::WHITE;
        const WINDOW_WIDTH: u32 = 100;

        fn new(_: &InvertParams) -> Self {
            Self
        }
        fn prepare(&mut self, _: f32) {}
        fn reset(&mut self) {}
        fn process(&mut self, _: &InvertParams, buf: &mut [f32]) {
            buf.iter_mut().for_each(|s| *s = -*s);
        }
        fn audible(p: &InvertParams) -> bool {
            p.audible.value()
        }
        fn panel(_: &mut Ui, _: &ParamSetter, _: &InvertParams) {}
    }

    /// Runs a constant stereo signal (L = 1.0, R = 0.5) through the pedal.
    fn run(pedal: &mut Pedal<Invert>) -> (Vec<f32>, Vec<f32>) {
        let (mut l, mut r) = (vec![1.0; 1000], vec![0.5; 1000]);
        pedal.run(&mut [&mut l, &mut r]);
        (l, r)
    }

    #[test]
    fn folds_to_mono_when_on() {
        let mut pedal = Pedal::<Invert>::default();
        pedal.prepare(48_000.0);
        pedal.reset();
        let (l, r) = run(&mut pedal);
        assert!(l.iter().chain(&r).all(|&s| s == -0.75));
    }

    #[test]
    fn stereo_passes_untouched_when_off_or_inaudible() {
        for inaudible in [false, true] {
            let mut pedal = Pedal::<Invert>::default();
            pedal.prepare(48_000.0);
            pedal.reset();
            let params = Arc::get_mut(&mut pedal.params).unwrap();
            let switch = if inaudible { &mut params.effect.audible } else { &mut params.enabled };
            *switch = BoolParam::new("Off", false);

            // Fades out over 12 ms = 576 samples without a jump...
            let (l, _) = run(&mut pedal);
            assert!(l.windows(2).all(|w| (w[1] - w[0]).abs() < 0.01));
            assert_eq!(l[999], 1.0);
            // ...and then leaves the signal alone.
            let (l, r) = run(&mut pedal);
            assert!(l.iter().all(|&s| s == 1.0) && r.iter().all(|&s| s == 0.5));
        }
    }
}
