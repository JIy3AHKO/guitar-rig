//! Turns one audio file into an instrument that is played with MIDI notes.

use nih_plug::prelude::*;
use nih_plug_egui::EguiState;
use pedal::params::{gain_param, percent_param};
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

mod editor;
mod engine;
mod sample;

use engine::Engine;
use sample::Sample;

#[derive(Clone, Copy, Debug, Enum, PartialEq)]
pub enum Mode {
    /// Plays to the end, however short the note is.
    #[id = "one_shot"]
    #[name = "One-shot"]
    OneShot,
    /// Plays while the key is held.
    #[id = "gate"]
    Gate,
    /// Like `Gate`, repeating the part from the loop start to the end.
    #[id = "loop"]
    Loop,
}

/// Positions in the sample are fractions of its length.
#[derive(Params)]
pub struct SamplerParams {
    editor_state: Arc<EguiState>,
    #[persist = "sample"]
    path: Mutex<PathBuf>,
    #[id = "mode"]
    mode: EnumParam<Mode>,
    #[id = "start"]
    start: FloatParam,
    #[id = "loop_start"]
    loop_start: FloatParam,
    #[id = "end"]
    end: FloatParam,
    #[id = "crossfade"]
    crossfade: FloatParam,
    /// Whether the loop is kept at the level it starts with.
    #[id = "level"]
    level: BoolParam,
    /// The key that plays the sample at its original speed.
    #[id = "root"]
    root: IntParam,
    #[id = "tune"]
    tune: FloatParam,
    /// How many times longer the sample takes than its pitch would make it.
    #[id = "stretch"]
    stretch: FloatParam,
    #[id = "attack"]
    attack: FloatParam,
    #[id = "decay"]
    decay: FloatParam,
    #[id = "sustain"]
    sustain: FloatParam,
    #[id = "release"]
    release: FloatParam,
    #[id = "gain"]
    gain: FloatParam,
}

impl Default for SamplerParams {
    fn default() -> Self {
        let time = |name: &str, default| {
            let range = FloatRange::Skewed { min: 1.0, max: 10_000.0, factor: FloatRange::skew_factor(-2.5) };
            FloatParam::new(name, default, range)
                .with_unit(" ms")
                .with_value_to_string(formatters::v2s_f32_rounded(0))
        };
        Self {
            editor_state: EguiState::from_size(editor::WIDTH, editor::HEIGHT),
            path: Mutex::default(),
            mode: EnumParam::new("Mode", Mode::Gate),
            start: percent_param("Start", 0.0, 1.0),
            loop_start: percent_param("Loop Start", 0.5, 1.0),
            end: percent_param("End", 1.0, 1.0),
            crossfade: percent_param("Crossfade", 0.2, 1.0),
            level: BoolParam::new("Level Loop", true),
            root: IntParam::new("Root", 60, IntRange::Linear { min: 0, max: 127 })
                .with_value_to_string(formatters::v2s_i32_note_formatter())
                .with_string_to_value(formatters::s2v_i32_note_formatter()),
            tune: FloatParam::new("Tune", 0.0, FloatRange::Linear { min: -100.0, max: 100.0 })
                .with_unit(" ct")
                .with_value_to_string(formatters::v2s_f32_rounded(0)),
            stretch: FloatParam::new(
                "Stretch",
                1.0,
                FloatRange::SymmetricalSkewed { min: 0.25, max: 4.0, factor: 1.0, center: 1.0 },
            )
            .with_unit("%")
            .with_value_to_string(formatters::v2s_f32_percentage(0))
            .with_string_to_value(formatters::s2v_f32_percentage()),
            attack: time("Attack", 1.0),
            decay: time("Decay", 1000.0),
            sustain: percent_param("Sustain", 1.0, 1.0),
            release: time("Release", 200.0),
            gain: gain_param("Gain", 0.0, -30.0, 12.0),
        }
    }
}

/// Gets samples to the audio thread and the window.
#[derive(Default)]
struct Shared {
    /// Whether the sample is new, and the sample. The audio thread swaps a new one
    /// with the one it had, which then stays here so that it's freed elsewhere.
    handoff: Mutex<(bool, Arc<Sample>)>,
    /// What the window shows.
    sample: Mutex<Arc<Sample>>,
    /// Why the last file couldn't be loaded.
    error: Mutex<String>,
}

impl Shared {
    fn publish(&self, sample: Sample) {
        let sample = Arc::new(sample);
        *self.handoff.lock().unwrap() = (true, sample.clone());
        *self.sample.lock().unwrap() = sample;
        self.error.lock().unwrap().clear();
    }
}

#[derive(Default)]
struct Sampler {
    params: Arc<SamplerParams>,
    shared: Arc<Shared>,
    engine: Engine,
}

impl Sampler {
    /// Never blocks: if a sample is just being handed over, it's taken next time.
    fn take_new_sample(&mut self) {
        if let Ok(mut handoff) = self.shared.handoff.try_lock() {
            if handoff.0 {
                handoff.0 = false;
                std::mem::swap(&mut handoff.1, &mut self.engine.sample);
                self.engine.reset();
            }
        }
    }
}

impl Plugin for Sampler {
    const NAME: &'static str = "pedanT Sampler";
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
        editor::create(self.params.clone(), self.shared.clone())
    }

    /// Also called when a session or preset is loaded, so this loads its sample.
    fn initialize(
        &mut self,
        _layout: &AudioIOLayout,
        buffer_config: &BufferConfig,
        _context: &mut impl InitContext<Self>,
    ) -> bool {
        self.engine.sr = buffer_config.sample_rate;
        let path = self.params.path.lock().unwrap().clone();
        let loaded = self.shared.sample.lock().unwrap().path.clone();
        if path.as_os_str().is_empty() {
            self.shared.publish(Sample::default());
        } else if path != loaded {
            let sample = Sample::load(&path);
            let error = sample.as_ref().err().cloned().unwrap_or_default();
            self.shared.publish(sample.unwrap_or_default());
            *self.shared.error.lock().unwrap() = error;
        }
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
        self.take_new_sample();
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

impl ClapPlugin for Sampler {
    const CLAP_ID: &'static str = "com.andrewluzan.pedant.sampler";
    const CLAP_DESCRIPTION: Option<&'static str> = None;
    const CLAP_MANUAL_URL: Option<&'static str> = None;
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] =
        &[ClapFeature::Instrument, ClapFeature::Sampler, ClapFeature::Stereo];
}

impl Vst3Plugin for Sampler {
    const VST3_CLASS_ID: [u8; 16] = *b"pedanTSampler___";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Instrument, Vst3SubCategory::Sampler];
}

nih_export_clap!(Sampler);
nih_export_vst3!(Sampler);
