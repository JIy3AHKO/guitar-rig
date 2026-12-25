//! A wavetable synthesizer in which nearly everything can be modulated.

use nih_plug::prelude::*;
use std::num::NonZeroU32;
use std::sync::atomic::Ordering;
use std::sync::{Arc, LazyLock};

mod delay;
mod editor;
mod engine;
mod factory;
mod filter;
mod fx;
mod insert;
mod modulation;
mod params;
mod voice;
mod wavetable;

use engine::{Engine, Position};
use params::{dest, SynthParams, LFOS};

/// Modulation is computed once in this many samples and interpolated in between.
const BLOCK: usize = 32;

/// Left and right.
type Frame = [f32; 2];

/// What the window shows of the newest voice.
struct Monitor {
    values: [AtomicF32; dest::COUNT],
    /// In cycles or steps, or negative if nothing plays.
    lfo_pos: [AtomicF32; LFOS],
}

struct Synth {
    params: Arc<SynthParams>,
    monitor: Arc<Monitor>,
    engine: Engine,
}

impl Default for Synth {
    fn default() -> Self {
        let params = Arc::new(SynthParams::default());
        let values = params.dests().map(|d| AtomicF32::new(d.value()));
        let monitor = Arc::new(Monitor { values, lfo_pos: Default::default() });
        Self { params, monitor, engine: Engine::new(48_000.0) }
    }
}

impl Plugin for Synth {
    const NAME: &'static str = "pedanT Synth";
    const VENDOR: &'static str = "Andrew Luzan";
    const URL: &'static str = "";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] =
        &[AudioIOLayout { main_output_channels: NonZeroU32::new(2), ..AudioIOLayout::const_default() }];

    /// For the wheels, the pressure and the sustain pedal.
    const MIDI_INPUT: MidiConfig = MidiConfig::MidiCCs;

    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        editor::create(self.params.clone(), self.monitor.clone())
    }

    fn initialize(
        &mut self,
        _layout: &AudioIOLayout,
        buffer_config: &BufferConfig,
        _context: &mut impl InitContext<Self>,
    ) -> bool {
        // Not in the audio thread.
        LazyLock::force(&wavetable::TABLES);
        self.engine = Engine::new(buffer_config.sample_rate);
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
        let transport = context.transport();
        let tempo = transport.tempo.unwrap_or(120.0).max(1.0);
        let beats = transport.pos_beats().filter(|_| transport.playing);
        let beats_per_sample = tempo / 60.0 / transport.sample_rate as f64;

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
            let at = Position { tempo, beats: beats.map(|b| b + pos as f64 * beats_per_sample) };
            self.engine.render(&self.params, at, &mut left[pos..end], &mut right[pos..end]);
            pos = end;
        }

        for (shown, value) in self.monitor.values.iter().zip(self.engine.values) {
            shown.store(value, Ordering::Relaxed);
        }
        for (shown, pos) in self.monitor.lfo_pos.iter().zip(self.engine.lfo_positions()) {
            // Exact enough for a window, however long the song is.
            shown.store((pos % 5040.0) as f32, Ordering::Relaxed);
        }
        if self.engine.active() {
            ProcessStatus::KeepAlive
        } else {
            ProcessStatus::Normal
        }
    }
}

impl ClapPlugin for Synth {
    const CLAP_ID: &'static str = "com.andrewluzan.pedant.synth";
    const CLAP_DESCRIPTION: Option<&'static str> = None;
    const CLAP_MANUAL_URL: Option<&'static str> = None;
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] =
        &[ClapFeature::Instrument, ClapFeature::Synthesizer, ClapFeature::Stereo];
}

impl Vst3Plugin for Synth {
    const VST3_CLASS_ID: [u8; 16] = *b"pedanTSynth_____";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Instrument, Vst3SubCategory::Synth];
}

nih_export_clap!(Synth);
nih_export_vst3!(Synth);
