//! Plugin parameters. IDs are part of saved sessions — never rename them.

use nih_plug::prelude::*;
use nih_plug_egui::EguiState;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

use crate::filter::{BandDesign, FilterType, Placement, Slope};

pub const NUM_BANDS: usize = 24;
pub const MIN_FREQ: f32 = 10.0;
pub const MAX_FREQ: f32 = 30_000.0;
pub const MAX_GAIN_DB: f32 = 30.0;
pub const MIN_Q: f32 = 0.025;
pub const MAX_Q: f32 = 40.0;

#[derive(Params)]
pub struct BandParams {
    /// Whether this band slot exists (shown on the graph).
    #[id = "used"]
    pub used: BoolParam,
    /// Band bypass (the slot stays visible).
    #[id = "on"]
    pub enabled: BoolParam,
    #[id = "type"]
    pub filter_type: EnumParam<FilterType>,
    #[id = "freq"]
    pub freq: FloatParam,
    #[id = "gain"]
    pub gain: FloatParam,
    #[id = "q"]
    pub q: FloatParam,
    #[id = "slope"]
    pub slope: EnumParam<Slope>,
    #[id = "place"]
    pub placement: EnumParam<Placement>,
}

impl BandParams {
    fn new(index: usize) -> Self {
        let n = index + 1;
        Self {
            used: BoolParam::new(format!("Band {n} Used"), false),
            enabled: BoolParam::new(format!("Band {n} Enabled"), true),
            filter_type: EnumParam::new(format!("Band {n} Shape"), FilterType::Bell),
            freq: FloatParam::new(
                format!("Band {n} Frequency"),
                1000.0,
                FloatRange::Skewed { min: MIN_FREQ, max: MAX_FREQ, factor: FloatRange::skew_factor(-2.2) },
            )
            .with_smoother(SmoothingStyle::Logarithmic(25.0))
            .with_value_to_string(Arc::new(format_freq))
            .with_string_to_value(formatters::s2v_f32_hz_then_khz()),
            gain: FloatParam::new(
                format!("Band {n} Gain"),
                0.0,
                FloatRange::Linear { min: -MAX_GAIN_DB, max: MAX_GAIN_DB },
            )
            .with_smoother(SmoothingStyle::Linear(25.0))
            .with_unit(" dB")
            .with_value_to_string(Arc::new(|v| format!("{v:+.2}"))),
            q: FloatParam::new(
                format!("Band {n} Q"),
                1.0,
                FloatRange::Skewed { min: MIN_Q, max: MAX_Q, factor: FloatRange::skew_factor(-2.0) },
            )
            .with_smoother(SmoothingStyle::Logarithmic(25.0))
            .with_value_to_string(Arc::new(|v| format!("{v:.3}"))),
            slope: EnumParam::new(format!("Band {n} Slope"), Slope::Db24),
            placement: EnumParam::new(format!("Band {n} Stereo Placement"), Placement::Stereo),
        }
    }

    pub fn is_active(&self) -> bool {
        self.used.value() && self.enabled.value()
    }

    /// The band's design from the (unsmoothed) parameter values.
    pub fn design(&self, gain_scale: f32) -> BandDesign {
        BandDesign {
            filter_type: self.filter_type.value(),
            slope: self.slope.value(),
            freq: self.freq.value(),
            gain_db: self.gain.value() * gain_scale,
            q: self.q.value(),
        }
    }
}

pub fn format_freq(v: f32) -> String {
    if v >= 1000.0 {
        format!("{:.2} kHz", v / 1000.0)
    } else {
        format!("{v:.1} Hz")
    }
}

/// Analyzer source selection (GUI setting, persisted with the state).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AnalyzerMode {
    Off,
    Pre,
    Post,
    PrePost,
}

impl AnalyzerMode {
    pub const ALL: [AnalyzerMode; 4] = [AnalyzerMode::Off, AnalyzerMode::Pre, AnalyzerMode::Post, AnalyzerMode::PrePost];

    pub fn name(self) -> &'static str {
        match self {
            AnalyzerMode::Off => "Off",
            AnalyzerMode::Pre => "Pre",
            AnalyzerMode::Post => "Post",
            AnalyzerMode::PrePost => "Pre + Post",
        }
    }

    pub fn shows_pre(self) -> bool {
        matches!(self, AnalyzerMode::Pre | AnalyzerMode::PrePost)
    }

    pub fn shows_post(self) -> bool {
        matches!(self, AnalyzerMode::Post | AnalyzerMode::PrePost)
    }
}

/// Display range of the EQ curve (± dB).
pub const DISPLAY_RANGES: [f32; 4] = [3.0, 6.0, 12.0, 30.0];

#[derive(Params)]
pub struct EqParams {
    #[persist = "editor-state"]
    pub editor_state: Arc<EguiState>,
    #[persist = "analyzer-mode"]
    pub analyzer_mode: Arc<AtomicU8>,
    #[persist = "display-range"]
    pub display_range: Arc<AtomicU8>,
    #[persist = "show-piano"]
    pub show_piano: Arc<AtomicU8>,

    #[id = "output"]
    pub output_gain: FloatParam,
    #[id = "gscale"]
    pub gain_scale: FloatParam,
    /// Listen to only what the EQ changes (output − input).
    #[id = "delta"]
    pub delta: BoolParam,
    #[id = "bypass"]
    pub bypass: BoolParam,

    #[nested(array, group = "Band")]
    pub bands: [BandParams; NUM_BANDS],
}

impl EqParams {
    pub fn analyzer_mode(&self) -> AnalyzerMode {
        AnalyzerMode::ALL[(self.analyzer_mode.load(Ordering::Relaxed) as usize).min(3)]
    }

    pub fn set_analyzer_mode(&self, m: AnalyzerMode) {
        self.analyzer_mode.store(m as u8, Ordering::Relaxed);
    }

    pub fn display_range_db(&self) -> f32 {
        DISPLAY_RANGES[(self.display_range.load(Ordering::Relaxed) as usize).min(DISPLAY_RANGES.len() - 1)]
    }
}

impl Default for EqParams {
    fn default() -> Self {
        Self {
            editor_state: EguiState::from_size(1100, 640),
            analyzer_mode: Arc::new(AtomicU8::new(AnalyzerMode::PrePost as u8)),
            display_range: Arc::new(AtomicU8::new(2)),
            show_piano: Arc::new(AtomicU8::new(1)),
            output_gain: FloatParam::new(
                "Output Gain",
                0.0,
                FloatRange::Linear { min: -36.0, max: 36.0 },
            )
            .with_smoother(SmoothingStyle::Linear(30.0))
            .with_unit(" dB")
            .with_value_to_string(Arc::new(|v| format!("{v:+.1}"))),
            gain_scale: FloatParam::new("Gain Scale", 1.0, FloatRange::Linear { min: 0.0, max: 2.0 })
                .with_unit("%")
                .with_value_to_string(formatters::v2s_f32_percentage(0))
                .with_string_to_value(formatters::s2v_f32_percentage()),
            delta: BoolParam::new("Delta", false),
            bypass: BoolParam::new("Bypass", false).make_bypass(),
            bands: std::array::from_fn(BandParams::new),
        }
    }
}
