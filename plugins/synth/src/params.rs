//! Plugin parameters. IDs are part of saved sessions — never rename them.

use nih_plug::prelude::*;
use nih_plug_egui::EguiState;
use pedal::graph::format_freq;
use pedal::params::{gain_param, percent_param};
use std::sync::Arc;

use crate::editor;
use crate::filter::FilterKind;
use crate::fx::FxKind;
use crate::insert::InsertKind;
use crate::modulation::{rate_hz, LfoShape, Source, StepShape};
use crate::wavetable::Table;

pub const OSCS: usize = 3;
pub const ENVS: usize = 4;
pub const LFOS: usize = 4;
pub const STEPS: usize = 16;
pub const MACROS: usize = 8;
pub const SLOTS: usize = 32;
pub const MAX_UNISON: usize = 8;

/// The parameters that can be modulated, as positions in [`SynthParams::dests`].
/// They are also saved in sessions: add new ones at the end.
pub mod dest {
    use super::*;
    pub const OSC: usize = 0;
    pub const MOD_OSC: usize = OSC + 5 * OSCS;
    pub const NOISE: usize = MOD_OSC + 2;
    pub const FEEDBACK: usize = NOISE + 3;
    pub const FILTER: usize = FEEDBACK + 2;
    pub const ROUTING: usize = FILTER + 3 * 2;
    pub const INSERT: usize = ROUTING + 2;
    pub const AMP: usize = INSERT + 2 * 2;
    pub const UNISON: usize = AMP + 2;
    pub const LFO: usize = UNISON + 2;
    pub const FX: usize = LFO + 2 * LFOS;
    pub const EQ: usize = FX + 4 * 2;
    pub const COUNT: usize = EQ + 4;

    /// The values of a group.
    pub fn group<const N: usize>(values: &[f32; COUNT], at: usize) -> [f32; N] {
        values[at..at + N].try_into().unwrap()
    }
}

fn percent(name: impl AsRef<str>, default: f32) -> FloatParam {
    percent_param(name.as_ref(), default, 1.0)
}

fn semitones(name: impl Into<String>, default: f32, max: f32) -> FloatParam {
    FloatParam::new(name, default, FloatRange::Linear { min: -max, max })
        .with_unit(" st")
        .with_value_to_string(Arc::new(|v| format!("{v:+.2}")))
}

/// Semitones too (69 is A4), so that modulation is musical and can track the keys.
fn frequency(name: impl Into<String>, default: f32) -> FloatParam {
    FloatParam::new(name, default, FloatRange::Linear { min: 15.0, max: 135.0 })
        .with_value_to_string(Arc::new(|note| format_freq(util::f32_midi_note_to_freq(note))))
        .with_string_to_value(Arc::new(|s| {
            formatters::s2v_f32_hz_then_khz()(s).map(|hz| 69.0 + 12.0 * (hz / 440.0).log2())
        }))
}

fn time(name: impl Into<String>, default: f32, min: f32) -> FloatParam {
    let range = FloatRange::Skewed { min, max: 10_000.0, factor: FloatRange::skew_factor(-2.5) };
    FloatParam::new(name, default, range).with_unit(" ms").with_value_to_string(formatters::v2s_f32_rounded(0))
}

#[derive(Clone, Copy, Debug, Enum, PartialEq)]
pub enum OscMode {
    /// Intensity is the share of the harmonics that is heard.
    #[id = "spectrum"]
    Spectrum,
    /// Intensity moves the formants up.
    #[id = "formant"]
    Formant,
    /// Intensity squeezes one half of the wave and stretches the other.
    #[id = "bend"]
    Bend,
}

#[derive(Params)]
pub struct OscParams {
    #[id = "osc_table"]
    pub table: EnumParam<Table>,
    #[id = "osc_mode"]
    pub mode: EnumParam<OscMode>,
    #[id = "osc_pitch"]
    pub pitch: FloatParam,
    #[id = "osc_position"]
    pub position: FloatParam,
    #[id = "osc_intensity"]
    pub intensity: FloatParam,
    #[id = "osc_amp"]
    pub amp: FloatParam,
    #[id = "osc_route"]
    pub route: FloatParam,
}

impl OscParams {
    fn new(i: usize) -> Self {
        let n = i + 1;
        Self {
            table: EnumParam::new(format!("Osc {n} Table"), Table::Basic),
            mode: EnumParam::new(format!("Osc {n} Mode"), OscMode::Spectrum),
            pitch: semitones(format!("Osc {n} Pitch"), 0.0, 48.0),
            position: percent(format!("Osc {n} Position"), 0.667),
            intensity: percent(format!("Osc {n} Intensity"), 1.0),
            amp: percent(format!("Osc {n} Amp"), if i == 0 { 0.8 } else { 0.0 }),
            route: percent(format!("Osc {n} F1-F2"), 0.0),
        }
    }
}

#[derive(Clone, Copy, Debug, Enum, PartialEq)]
pub enum ModOscMode {
    #[id = "ring"]
    Ring,
    #[id = "phase"]
    Phase,
    #[id = "position"]
    Position,
    #[id = "filter"]
    #[name = "Filter FM"]
    Filter,
}

/// Which oscillators the modulation oscillator affects.
#[derive(Clone, Copy, Debug, Enum, PartialEq)]
pub enum ModOscTarget {
    #[id = "all"]
    All,
    #[id = "osc1"]
    #[name = "Osc 1"]
    Osc1,
    #[id = "osc2"]
    #[name = "Osc 2"]
    Osc2,
    #[id = "osc3"]
    #[name = "Osc 3"]
    Osc3,
}

#[derive(Params)]
pub struct ModOscParams {
    #[id = "mod_mode"]
    pub mode: EnumParam<ModOscMode>,
    #[id = "mod_target"]
    pub target: EnumParam<ModOscTarget>,
    #[id = "mod_pitch"]
    pub pitch: FloatParam,
    #[id = "mod_amount"]
    pub amount: FloatParam,
}

#[derive(Params)]
pub struct FilterParams {
    #[id = "filter_type"]
    pub kind: EnumParam<FilterKind>,
    #[id = "filter_cutoff"]
    pub cutoff: FloatParam,
    #[id = "filter_reso"]
    pub resonance: FloatParam,
    #[id = "filter_drive"]
    pub drive: FloatParam,
}

impl FilterParams {
    fn new(i: usize) -> Self {
        let n = i + 1;
        let kind = if i == 0 { FilterKind::Lowpass24 } else { FilterKind::Off };
        Self {
            kind: EnumParam::new(format!("Filter {n} Type"), kind),
            cutoff: frequency(format!("Filter {n} Cutoff"), 90.0),
            resonance: percent(format!("Filter {n} Resonance"), 0.2),
            drive: percent(format!("Filter {n} Drive"), 0.0),
        }
    }
}

#[derive(Clone, Copy, Debug, Enum, PartialEq)]
pub enum InsertPlace {
    #[id = "filter1"]
    #[name = "Before F1"]
    Filter1,
    #[id = "filter2"]
    #[name = "Before F2"]
    Filter2,
    #[id = "after"]
    #[name = "After filters"]
    After,
}

#[derive(Params)]
pub struct InsertParams {
    #[id = "insert_type"]
    pub kind: EnumParam<InsertKind>,
    #[id = "insert_place"]
    pub place: EnumParam<InsertPlace>,
    #[id = "insert_mix"]
    pub mix: FloatParam,
    #[id = "insert_amount"]
    pub amount: FloatParam,
}

impl InsertParams {
    fn new(i: usize) -> Self {
        let n = i + 1;
        Self {
            kind: EnumParam::new(format!("Insert {n} Type"), InsertKind::Off),
            place: EnumParam::new(format!("Insert {n} Place"), InsertPlace::After),
            mix: percent(format!("Insert {n} Mix"), 1.0),
            amount: percent(format!("Insert {n} Amount"), 0.5),
        }
    }
}

#[derive(Clone, Copy, Debug, Enum, PartialEq)]
pub enum VoiceMode {
    #[id = "poly"]
    Poly,
    /// One voice; every key starts the envelopes.
    #[id = "mono"]
    Mono,
    /// One voice; the envelopes go on while keys overlap.
    #[id = "legato"]
    Legato,
}

#[derive(Params)]
pub struct VoiceParams {
    #[id = "voice_mode"]
    pub mode: EnumParam<VoiceMode>,
    #[id = "unison"]
    pub unison: IntParam,
    #[id = "detune"]
    pub detune: FloatParam,
    #[id = "spread"]
    pub spread: FloatParam,
    #[id = "glide"]
    pub glide: FloatParam,
    #[id = "bend"]
    pub bend: IntParam,
    /// Oscillators start every note at the same phase, otherwise at a random one.
    #[id = "restart"]
    pub restart: BoolParam,
}

#[derive(Clone, Copy, Debug, Enum, PartialEq)]
pub enum EnvMode {
    #[id = "gate"]
    Gate,
    /// Runs to the end, however short the note is.
    #[id = "one_shot"]
    #[name = "One-shot"]
    OneShot,
    /// Repeats attack and decay while the key is held.
    #[id = "loop"]
    Loop,
}

#[derive(Params)]
pub struct EnvParams {
    #[id = "env_mode"]
    pub mode: EnumParam<EnvMode>,
    #[id = "env_delay"]
    pub delay: FloatParam,
    #[id = "env_attack"]
    pub attack: FloatParam,
    #[id = "env_decay"]
    pub decay: FloatParam,
    #[id = "env_sustain"]
    pub sustain: FloatParam,
    #[id = "env_release"]
    pub release: FloatParam,
}

impl EnvParams {
    fn new(i: usize) -> Self {
        let n = i + 1;
        Self {
            mode: EnumParam::new(format!("Env {n} Mode"), EnvMode::Gate),
            delay: time(format!("Env {n} Delay"), 0.0, 0.0),
            attack: time(format!("Env {n} Attack"), 2.0, 1.0),
            decay: time(format!("Env {n} Decay"), 800.0, 1.0),
            sustain: percent(format!("Env {n} Sustain"), if i == ENVS - 1 { 0.8 } else { 0.0 }),
            release: time(format!("Env {n} Release"), 200.0, 1.0),
        }
    }
}

#[derive(Clone, Copy, Debug, Enum, PartialEq)]
pub enum LfoKind {
    #[id = "lfo"]
    #[name = "LFO"]
    Lfo,
    #[id = "steps"]
    Steps,
}

#[derive(Params)]
pub struct StepParams {
    #[id = "step_level"]
    pub level: FloatParam,
    #[id = "step_shape"]
    pub shape: EnumParam<StepShape>,
}

#[derive(Params)]
pub struct LfoParams {
    #[id = "lfo_kind"]
    pub kind: EnumParam<LfoKind>,
    #[id = "lfo_sync"]
    pub sync: BoolParam,
    /// Every voice has its own, which starts with the note. Otherwise they share one.
    #[id = "lfo_restart"]
    pub restart: BoolParam,
    /// Of a cycle, or of a step. A note length if synced.
    #[id = "lfo_rate"]
    pub rate: FloatParam,
    #[id = "lfo_fade"]
    pub fade: FloatParam,
    #[id = "lfo_shape_a"]
    pub shape_a: EnumParam<LfoShape>,
    #[id = "lfo_shape_b"]
    pub shape_b: EnumParam<LfoShape>,
    #[id = "lfo_morph"]
    pub morph: FloatParam,
    #[id = "lfo_phase"]
    pub phase: FloatParam,
    #[id = "lfo_length"]
    pub length: IntParam,
    #[id = "lfo_glide"]
    pub glide: FloatParam,
    #[nested(array)]
    pub steps: [StepParams; STEPS],
}

impl LfoParams {
    fn new(i: usize) -> Self {
        let n = i + 1;
        Self {
            // Two of each to start with.
            kind: EnumParam::new(format!("LFO {n} Kind"), if i < 2 { LfoKind::Lfo } else { LfoKind::Steps }),
            sync: BoolParam::new(format!("LFO {n} Sync"), i >= 2),
            restart: BoolParam::new(format!("LFO {n} Restart"), false),
            rate: FloatParam::new(format!("LFO {n} Rate"), if i < 2 { 0.5 } else { 13.0 / 15.0 }, FloatRange::Linear { min: 0.0, max: 1.0 })
                .with_unit(" Hz")
                .with_value_to_string(Arc::new(|v| format!("{:.2}", rate_hz(v))))
                .with_string_to_value(Arc::new(|s| {
                    let hz: f32 = s.trim().trim_end_matches("Hz").trim_end().parse().ok()?;
                    Some((hz / rate_hz(0.0)).log(1000.0).clamp(0.0, 1.0))
                })),
            fade: time(format!("LFO {n} Fade-in"), 0.0, 0.0),
            shape_a: EnumParam::new(format!("LFO {n} Shape A"), LfoShape::Sine),
            shape_b: EnumParam::new(format!("LFO {n} Shape B"), LfoShape::Square),
            morph: percent(format!("LFO {n} Morph"), 0.0),
            phase: percent(format!("LFO {n} Phase"), 0.0),
            length: IntParam::new(format!("LFO {n} Length"), STEPS as i32, IntRange::Linear { min: 1, max: STEPS as i32 }),
            glide: percent(format!("LFO {n} Glide"), 0.0),
            steps: std::array::from_fn(|s| StepParams {
                level: percent(format!("LFO {n} Step {} Level", s + 1), if s % 4 == 0 { 1.0 } else { 0.5 })
                    .non_automatable(),
                shape: EnumParam::new(format!("LFO {n} Step {} Shape", s + 1), StepShape::Hold).non_automatable(),
            }),
        }
    }
}

/// One modulation: `source` × `via` × `amount` is added to a parameter.
#[derive(Params)]
pub struct SlotParams {
    #[id = "slot_source"]
    pub source: EnumParam<Source>,
    /// Scales the modulation, for example by the velocity.
    #[id = "slot_via"]
    pub via: EnumParam<Source>,
    /// 0 is none, otherwise the position in [`SynthParams::dests`] + 1.
    #[id = "slot_dest"]
    pub dest: IntParam,
    #[id = "slot_amount"]
    pub amount: FloatParam,
}

impl SlotParams {
    fn new(i: usize, names: Arc<Vec<String>>) -> Self {
        let n = i + 1;
        // The first envelope opens the filter.
        let (source, dest, amount) = if i == 0 { (Source::Env1, dest::FILTER + 1, 0.35) } else { (Source::Off, 0, 0.0) };
        let range = IntRange::Linear { min: 0, max: dest::COUNT as i32 };
        let names2 = names.clone();
        Self {
            source: EnumParam::new(format!("Mod {n} Source"), source).non_automatable(),
            via: EnumParam::new(format!("Mod {n} Via"), Source::Off).non_automatable(),
            dest: IntParam::new(format!("Mod {n} Destination"), dest as i32, range)
                .with_value_to_string(Arc::new(move |v| names[v as usize].clone()))
                .with_string_to_value(Arc::new(move |s| names2.iter().position(|n| n == s).map(|i| i as i32)))
                .non_automatable(),
            amount: FloatParam::new(format!("Mod {n} Amount"), amount, FloatRange::Linear { min: -1.0, max: 1.0 })
                .with_unit("%")
                .with_value_to_string(Arc::new(|v| format!("{:+.1}", v * 100.0)))
                .with_string_to_value(formatters::s2v_f32_percentage()),
        }
    }

    /// Whether it does anything.
    pub fn used(&self) -> bool {
        self.source.value() != Source::Off && self.dest.value() > 0
    }
}

#[derive(Params)]
pub struct MacroParams {
    #[id = "macro"]
    pub value: FloatParam,
}

/// What `a`, `b` and `c` do depends on the effect.
#[derive(Params)]
pub struct FxParams {
    #[id = "fx_type"]
    pub kind: EnumParam<FxKind>,
    #[id = "fx_mix"]
    pub mix: FloatParam,
    #[id = "fx_a"]
    pub a: FloatParam,
    #[id = "fx_b"]
    pub b: FloatParam,
    #[id = "fx_c"]
    pub c: FloatParam,
}

impl FxParams {
    fn new(i: usize) -> Self {
        let n = i + 1;
        Self {
            kind: EnumParam::new(format!("FX {n} Type"), FxKind::Off),
            mix: percent(format!("FX {n} Mix"), 0.4),
            a: percent(format!("FX {n} A"), 0.5),
            b: percent(format!("FX {n} B"), 0.5),
            c: percent(format!("FX {n} C"), 0.5),
        }
    }
}

#[derive(Params)]
pub struct SynthParams {
    pub editor_state: Arc<EguiState>,

    #[nested(array, group = "Oscillator")]
    pub osc: [OscParams; OSCS],
    #[nested(group = "Modulation Oscillator")]
    pub mod_osc: ModOscParams,
    #[id = "noise_color"]
    pub noise_color: FloatParam,
    #[id = "noise_amp"]
    pub noise_amp: FloatParam,
    #[id = "noise_route"]
    pub noise_route: FloatParam,
    #[id = "feedback_amp"]
    pub feedback_amp: FloatParam,
    #[id = "feedback_route"]
    pub feedback_route: FloatParam,

    #[nested(array, group = "Filter")]
    pub filter: [FilterParams; 2],
    /// How much of filter 1 goes into filter 2.
    #[id = "series"]
    pub series: FloatParam,
    /// Which filter is heard.
    #[id = "filter_mix"]
    pub filter_mix: FloatParam,
    #[nested(array, group = "Insert")]
    pub insert: [InsertParams; 2],

    #[id = "pan"]
    pub pan: FloatParam,
    #[id = "amp_level"]
    pub amp_level: FloatParam,
    /// How much the velocity sets the level.
    #[id = "amp_velocity"]
    pub amp_velocity: FloatParam,
    #[nested(group = "Voice")]
    pub voice: VoiceParams,

    /// The last one is the envelope of the level.
    #[nested(array, group = "Envelope")]
    pub env: [EnvParams; ENVS],
    #[nested(array, group = "LFO")]
    pub lfo: [LfoParams; LFOS],
    #[nested(array, group = "Macro")]
    pub macros: [MacroParams; MACROS],
    #[nested(array, group = "Modulation")]
    pub slots: [SlotParams; SLOTS],

    #[nested(array, group = "FX")]
    pub fx: [FxParams; 2],
    #[id = "eq_low"]
    pub eq_low: FloatParam,
    #[id = "eq_freq"]
    pub eq_freq: FloatParam,
    #[id = "eq_peak"]
    pub eq_peak: FloatParam,
    #[id = "eq_high"]
    pub eq_high: FloatParam,
    #[id = "volume"]
    pub volume: FloatParam,
}

impl Default for SynthParams {
    fn default() -> Self {
        let eq_gain = |name: &str| {
            FloatParam::new(name, 0.0, FloatRange::Linear { min: -18.0, max: 18.0 })
                .with_unit(" dB")
                .with_value_to_string(Arc::new(|v| format!("{v:+.1}")))
        };
        let mut params = Self {
            editor_state: EguiState::from_size(editor::WIDTH, editor::HEIGHT),
            osc: std::array::from_fn(OscParams::new),
            mod_osc: ModOscParams {
                mode: EnumParam::new("Mod Osc Mode", ModOscMode::Phase),
                target: EnumParam::new("Mod Osc Target", ModOscTarget::All),
                pitch: semitones("Mod Osc Pitch", 0.0, 48.0),
                amount: percent("Mod Osc Amount", 0.0),
            },
            noise_color: percent("Noise Color", 0.5),
            noise_amp: percent("Noise Amp", 0.0),
            noise_route: percent("Noise F1-F2", 0.0),
            feedback_amp: percent("Feedback Amp", 0.0),
            feedback_route: percent("Feedback F1-F2", 0.0),
            filter: std::array::from_fn(FilterParams::new),
            series: percent("Filter Series", 0.0),
            filter_mix: percent("Filter Mix", 0.0),
            insert: std::array::from_fn(InsertParams::new),
            pan: FloatParam::new("Pan", 0.0, FloatRange::Linear { min: -1.0, max: 1.0 })
                .with_value_to_string(formatters::v2s_f32_panning())
                .with_string_to_value(formatters::s2v_f32_panning()),
            amp_level: percent("Amp Level", 1.0),
            amp_velocity: percent("Amp Velocity", 0.5),
            voice: VoiceParams {
                mode: EnumParam::new("Voice Mode", VoiceMode::Poly),
                unison: IntParam::new("Unison", 1, IntRange::Linear { min: 1, max: MAX_UNISON as i32 }),
                detune: percent("Unison Detune", 0.2),
                spread: percent("Unison Spread", 0.5),
                glide: time("Glide", 0.0, 0.0),
                bend: IntParam::new("Bend Range", 2, IntRange::Linear { min: 0, max: 24 }).with_unit(" st"),
                restart: BoolParam::new("Osc Restart", false),
            },
            env: std::array::from_fn(EnvParams::new),
            lfo: std::array::from_fn(LfoParams::new),
            macros: std::array::from_fn(|i| MacroParams { value: percent(format!("Macro {}", i + 1), 0.0) }),
            slots: std::array::from_fn(|i| SlotParams::new(i, Arc::default())),
            fx: std::array::from_fn(FxParams::new),
            eq_low: eq_gain("EQ Low"),
            eq_freq: frequency("EQ Frequency", 81.0),
            eq_peak: eq_gain("EQ Peak"),
            eq_high: eq_gain("EQ High"),
            volume: gain_param("Volume", -6.0, -60.0, 6.0),
        };
        let names = std::iter::once("Off").chain(params.dests().map(|p| p.name()));
        let names = Arc::new(names.map(str::to_owned).collect::<Vec<_>>());
        params.slots = std::array::from_fn(|i| SlotParams::new(i, names.clone()));
        params
    }
}

impl SynthParams {
    /// What can be modulated, in the order that [`dest`] describes.
    pub fn dests(&self) -> [&FloatParam; dest::COUNT] {
        let mut all = (self.osc.iter().flat_map(|o| [&o.pitch, &o.position, &o.intensity, &o.amp, &o.route]))
            .chain([&self.mod_osc.pitch, &self.mod_osc.amount])
            .chain([&self.noise_color, &self.noise_amp, &self.noise_route])
            .chain([&self.feedback_amp, &self.feedback_route])
            .chain(self.filter.iter().flat_map(|f| [&f.cutoff, &f.resonance, &f.drive]))
            .chain([&self.series, &self.filter_mix])
            .chain(self.insert.iter().flat_map(|i| [&i.mix, &i.amount]))
            .chain([&self.pan, &self.amp_level])
            .chain([&self.voice.detune, &self.voice.spread])
            .chain(self.lfo.iter().flat_map(|l| [&l.rate, &l.morph]))
            .chain(self.fx.iter().flat_map(|f| [&f.mix, &f.a, &f.b, &f.c]))
            .chain([&self.eq_low, &self.eq_freq, &self.eq_peak, &self.eq_high]);
        std::array::from_fn(|_| all.next().unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn ids_and_names_are_unique() {
        let params = SynthParams::default();
        let map = params.param_map();
        let ids: HashSet<_> = map.iter().map(|(id, ..)| id).collect();
        // SAFETY: `params` outlives the pointers.
        let names: HashSet<_> = map.iter().map(|(_, p, _)| unsafe { p.name() }).collect();
        assert_eq!((ids.len(), names.len()), (map.len(), map.len()));
    }

    #[test]
    fn dests_are_where_the_engine_looks_for_them() {
        let p = SynthParams::default();
        let dests = p.dests();
        for (at, param) in [
            (dest::OSC + 5, &p.osc[1].pitch),
            (dest::MOD_OSC, &p.mod_osc.pitch),
            (dest::NOISE, &p.noise_color),
            (dest::FEEDBACK, &p.feedback_amp),
            (dest::FILTER, &p.filter[0].cutoff),
            (dest::ROUTING, &p.series),
            (dest::INSERT, &p.insert[0].mix),
            (dest::AMP, &p.pan),
            (dest::UNISON, &p.voice.detune),
            (dest::LFO, &p.lfo[0].rate),
            (dest::FX, &p.fx[0].mix),
            (dest::EQ, &p.eq_low),
            (dest::COUNT - 1, &p.eq_high),
        ] {
            assert!(std::ptr::eq(dests[at], param), "{} instead of {}", dests[at].name(), param.name());
        }
        assert_eq!(p.slots[0].dest.to_string(), "Filter 1 Cutoff");
    }
}
