//! An electric piano with tines, made of physics instead of samples.

use nih_plug::prelude::*;
use nih_plug_egui::EguiState;
use pedal::params::{gain_param, percent_param};
use std::num::NonZeroU32;
use std::sync::Arc;

mod editor;
mod engine;
mod factory;

use engine::Engine;

#[derive(Params)]
pub struct EPianoParams {
    editor_state: Arc<EguiState>,
    /// How hard the tips of the hammers are.
    #[id = "hammer"]
    hammer: FloatParam,
    /// How much of the high modes of the tines is heard.
    #[id = "tine"]
    tine: FloatParam,
    /// How far the tines are from the middle of the pickups, relative to the distance.
    #[id = "offset"]
    offset: FloatParam,
    /// Between the tines and the pickups.
    #[id = "distance"]
    distance: FloatParam,
    #[id = "decay"]
    decay: FloatParam,
    #[id = "tremolo_rate"]
    tremolo_rate: FloatParam,
    #[id = "tremolo"]
    tremolo: FloatParam,
    #[id = "gain"]
    gain: FloatParam,
}

impl Default for EPianoParams {
    fn default() -> Self {
        let factor = |name: &str, max: f32| {
            let range = FloatRange::SymmetricalSkewed { min: 1.0 / max, max, factor: 1.0, center: 1.0 };
            FloatParam::new(name, 1.0, range)
                .with_smoother(SmoothingStyle::Linear(30.0))
                .with_unit("%")
                .with_value_to_string(formatters::v2s_f32_percentage(0))
                .with_string_to_value(formatters::s2v_f32_percentage())
        };
        Self {
            editor_state: EguiState::from_size(editor::WIDTH, editor::HEIGHT),
            hammer: percent_param("Hammer", 0.5, 1.0),
            tine: percent_param("Tine", 0.5, 1.0),
            offset: percent_param("Offset", 0.6, 1.5),
            distance: factor("Distance", 3.0),
            decay: factor("Decay", 4.0),
            tremolo_rate: FloatParam::new(
                "Trem Rate",
                5.0,
                FloatRange::Skewed { min: 0.5, max: 12.0, factor: FloatRange::skew_factor(-1.0) },
            )
            .with_unit(" Hz")
            .with_value_to_string(formatters::v2s_f32_rounded(1)),
            tremolo: percent_param("Tremolo", 0.0, 1.0),
            gain: gain_param("Gain", 0.0, -30.0, 12.0),
        }
    }
}

#[derive(Default)]
struct EPiano {
    params: Arc<EPianoParams>,
    engine: Engine,
}

impl Plugin for EPiano {
    const NAME: &'static str = "pedanT E-Piano";
    const VENDOR: &'static str = "Andrew Luzan";
    const URL: &'static str = "";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] =
        &[AudioIOLayout { main_output_channels: NonZeroU32::new(2), ..AudioIOLayout::const_default() }];

    /// For the pitch bend and the sustain pedal.
    const MIDI_INPUT: MidiConfig = MidiConfig::MidiCCs;

    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        editor::create(self.params.clone())
    }

    fn initialize(
        &mut self,
        _layout: &AudioIOLayout,
        buffer_config: &BufferConfig,
        _context: &mut impl InitContext<Self>,
    ) -> bool {
        self.engine.sr = buffer_config.sample_rate;
        true
    }

    fn reset(&mut self) {
        self.engine.reset();
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        _aux: &mut AuxiliaryBuffers,
        context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        let [left, right] = buffer.as_slice() else { return ProcessStatus::Error("Not stereo") };
        let len = left.len();
        let mut event = context.next_event();
        let mut pos = 0;
        while pos < len {
            while let Some(now) = event.filter(|e| e.timing() as usize <= pos) {
                self.engine.event(&self.params, now);
                event = context.next_event();
            }
            let end = event.map_or(len, |e| (e.timing() as usize).min(len));
            self.engine.render(&self.params, &mut left[pos..end], &mut right[pos..end]);
            pos = end;
        }
        if self.engine.active() {
            ProcessStatus::KeepAlive
        } else {
            ProcessStatus::Normal
        }
    }
}

impl ClapPlugin for EPiano {
    const CLAP_ID: &'static str = "com.andrewluzan.pedant.epiano";
    const CLAP_DESCRIPTION: Option<&'static str> = None;
    const CLAP_MANUAL_URL: Option<&'static str> = None;
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] =
        &[ClapFeature::Instrument, ClapFeature::Synthesizer, ClapFeature::Stereo];
}

impl Vst3Plugin for EPiano {
    const VST3_CLASS_ID: [u8; 16] = *b"pedanTEPiano____";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Instrument, Vst3SubCategory::Piano];
}

nih_export_clap!(EPiano);
nih_export_vst3!(EPiano);
