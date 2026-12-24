//! Three-band compressor.
//!
//! Signal flow: Linkwitz-Riley crossovers -> per band: stereo-linked peak
//! detector -> soft-knee gain computer -> attack / release -> gain -> sum.
//! With no compression the bands sum back to a flat response.

use nih_plug::prelude::*;
use pedal::egui::{pos2, vec2, Align, Color32, Layout, Rect, RichText, Sense, Ui};
use pedal::analyzer::{Ring, FFT_SIZE};
use pedal::filters::{Biquad, BiquadCoefs};
use pedal::params::gain_param;
use pedal::theme::band_color;
use pedal::widgets::{labeled_knob, TEXT, TEXT_DIM, TRACK};
use pedal::{Effect, Pedal};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

mod graph;

const BANDS: usize = 3;
const BAND_NAMES: [&str; BANDS] = ["LOW", "MID", "HIGH"];
const KNEE_DB: f32 = 6.0;
const KNOB: f32 = 60.0;
const COLUMN_WIDTH: f32 = 380.0;
const COLUMN_GAP: f32 = 12.0;

#[derive(Params)]
struct BandParams {
    #[id = "threshold"]
    threshold: FloatParam,
    #[id = "ratio"]
    ratio: FloatParam,
    #[id = "attack"]
    attack: FloatParam,
    #[id = "release"]
    release: FloatParam,
    #[id = "gain"]
    gain: FloatParam,
}

impl BandParams {
    fn new(band: &str, attack: f32, release: f32) -> Self {
        let time = |name: &str, default, min, max| {
            FloatParam::new(
                format!("{band} {name}"),
                default,
                FloatRange::Skewed { min, max, factor: FloatRange::skew_factor(-2.0) },
            )
            .with_unit(" ms")
            .with_value_to_string(formatters::v2s_f32_rounded(1))
        };
        Self {
            threshold: FloatParam::new(
                format!("{band} Threshold"),
                -18.0,
                FloatRange::Linear { min: -60.0, max: 0.0 },
            )
            .with_unit(" dB")
            .with_value_to_string(formatters::v2s_f32_rounded(1)),
            ratio: FloatParam::new(
                format!("{band} Ratio"),
                3.0,
                FloatRange::Skewed { min: 1.0, max: 20.0, factor: FloatRange::skew_factor(-1.5) },
            )
            .with_value_to_string(formatters::v2s_compression_ratio(1))
            .with_string_to_value(formatters::s2v_compression_ratio()),
            attack: time("Attack", attack, 0.1, 100.0),
            release: time("Release", release, 10.0, 1000.0),
            gain: gain_param(&format!("{band} Gain"), 0.0, -18.0, 18.0),
        }
    }
}

#[derive(Default)]
struct Meter {
    peak: AtomicF32,
    reduction_db: AtomicF32,
}

/// Published by the audio thread for the window.
#[derive(Default)]
struct Display {
    sample_rate: AtomicF32,
    pre: Ring,
    post: Ring,
    meters: [Meter; BANDS],
}

#[derive(Params)]
pub struct MultibandParams {
    #[id = "low_mid"]
    low_mid: FloatParam,
    #[id = "mid_high"]
    mid_high: FloatParam,
    #[nested(array, group = "Band")]
    bands: [BandParams; BANDS],
    display: Arc<Display>,
    /// Used only by the window.
    view: Mutex<graph::View>,
}

impl Default for MultibandParams {
    fn default() -> Self {
        // The ranges don't overlap, so the crossovers can't swap places.
        let crossover = |name: &str, default, min, max| {
            FloatParam::new(name, default, FloatRange::Skewed { min, max, factor: FloatRange::skew_factor(-1.0) })
                .with_smoother(SmoothingStyle::Logarithmic(30.0))
                .with_unit(" Hz")
                .with_value_to_string(formatters::v2s_f32_rounded(0))
        };
        Self {
            low_mid: crossover("Low/Mid Crossover", 200.0, 40.0, 600.0),
            mid_high: crossover("Mid/High Crossover", 2500.0, 800.0, 10_000.0),
            bands: [
                BandParams::new("Low", 10.0, 120.0),
                BandParams::new("Mid", 10.0, 100.0),
                BandParams::new("High", 5.0, 80.0),
            ],
            display: Arc::default(),
            view: Mutex::default(),
        }
    }
}

/// 4th-order Linkwitz-Riley band split.
#[derive(Clone, Copy, Default)]
struct Split {
    low: [Biquad; 2],
    high: [Biquad; 2],
}

impl Split {
    fn set_frequency(&mut self, sr: f32, freq: f32) {
        let q = std::f32::consts::FRAC_1_SQRT_2;
        self.low.iter_mut().for_each(|f| f.coefs = BiquadCoefs::lowpass(sr, freq, q));
        self.high.iter_mut().for_each(|f| f.coefs = BiquadCoefs::highpass(sr, freq, q));
    }

    fn process(&mut self, x: f32) -> (f32, f32) {
        let run = |filters: &mut [Biquad; 2]| filters.iter_mut().fold(x, |x, f| f.process(x));
        (run(&mut self.low), run(&mut self.high))
    }
}

/// Splits one channel into bands.
#[derive(Clone, Copy, Default)]
struct Crossover {
    low_mid: Split,
    mid_high: Split,
    /// Gives the low band the phase shift the others get from `mid_high`.
    low_phase: Split,
}

impl Crossover {
    fn process(&mut self, x: f32) -> [f32; BANDS] {
        let (low, rest) = self.low_mid.process(x);
        let (mid, high) = self.mid_high.process(rest);
        let (a, b) = self.low_phase.process(low);
        [a + b, mid, high]
    }
}

/// How many dB to turn down a signal at `level_db`.
fn reduction_db(level_db: f32, threshold_db: f32, ratio: f32) -> f32 {
    let over = level_db - threshold_db;
    let effective = if over <= -KNEE_DB / 2.0 {
        0.0
    } else if over < KNEE_DB / 2.0 {
        (over + KNEE_DB / 2.0).powi(2) / (2.0 * KNEE_DB)
    } else {
        over
    };
    effective * (1.0 - 1.0 / ratio)
}

/// Gain reduction smoothing: held by the release, then smoothed by the attack.
#[derive(Clone, Copy, Default)]
struct Envelope {
    held: f32,
    reduction: f32,
}

pub struct Multiband {
    sr: f32,
    display: Arc<Display>,
    crossovers: [Crossover; 2],
    frequencies: (f32, f32),
    envelopes: [Envelope; BANDS],
    peaks: [f32; BANDS],
}

/// Feeds the spectrum analyzer with the average of the channels.
fn analyze(ring: &Ring, channels: &[&mut [f32]]) {
    for i in 0..channels[0].len() {
        ring.push(&[channels.iter().map(|ch| ch[i]).sum::<f32>() / channels.len() as f32]);
    }
}

impl Multiband {
    fn run(&mut self, p: &MultibandParams, channels: &mut [&mut [f32]]) {
        analyze(&self.display.pre, channels);
        let len = channels[0].len();
        let frequencies = (p.low_mid.smoothed.next_step(len as u32), p.mid_high.smoothed.next_step(len as u32));
        if frequencies != self.frequencies {
            for c in self.crossovers.iter_mut() {
                c.low_mid.set_frequency(self.sr, frequencies.0);
                c.mid_high.set_frequency(self.sr, frequencies.1);
                c.low_phase.set_frequency(self.sr, frequencies.1);
            }
            self.frequencies = frequencies;
        }

        let coefficient = |ms: f32| (-1000.0 / (ms * self.sr)).exp();
        let times = p.bands.each_ref().map(|b| (coefficient(b.attack.value()), coefficient(b.release.value())));
        let meter_decay = coefficient(300.0);

        for i in 0..len {
            let mut split = [[0.0f32; BANDS]; 2];
            for ((split, crossover), ch) in split.iter_mut().zip(&mut self.crossovers).zip(channels.iter_mut()) {
                *split = crossover.process(ch[i]);
                ch[i] = 0.0;
            }
            for (b, band) in p.bands.iter().enumerate() {
                // Both channels get the same gain, so the stereo image stays put.
                let peak = split[0][b].abs().max(split[1][b].abs());
                self.peaks[b] = peak.max(self.peaks[b] * meter_decay);

                let target = reduction_db(util::gain_to_db(peak), band.threshold.value(), band.ratio.value());
                let (attack, release) = times[b];
                let e = &mut self.envelopes[b];
                e.held = target.max(target + (e.held - target) * release);
                e.reduction = e.held + (e.reduction - e.held) * attack;

                let gain = util::db_to_gain(-e.reduction) * band.gain.smoothed.next();
                for (ch, split) in channels.iter_mut().zip(&split) {
                    ch[i] += split[b] * gain;
                }
            }
        }

        analyze(&self.display.post, channels);
        for (b, meter) in self.display.meters.iter().enumerate() {
            meter.peak.store(self.peaks[b], Ordering::Relaxed);
            meter.reduction_db.store(self.envelopes[b].reduction, Ordering::Relaxed);
        }
    }
}

impl Effect for Multiband {
    type Params = MultibandParams;

    const NAME: &'static str = "pedanT Multiband";
    const CLAP_ID: &'static str = "com.andrewluzan.pedant.multiband";
    const VST3_ID: [u8; 16] = *b"pedanTMultiband_";
    const CLAP_FEATURE: ClapFeature = ClapFeature::Compressor;
    const VST3_CATEGORY: Vst3SubCategory = Vst3SubCategory::Dynamics;
    const ACCENT: Color32 = Color32::from_rgb(208, 70, 84);
    const WINDOW_WIDTH: u32 = 1196;
    const WINDOW_HEIGHT: u32 = 600;

    fn new(p: &MultibandParams) -> Self {
        let sr = 48_000.0;
        p.display.sample_rate.store(sr, Ordering::Relaxed);
        Self {
            sr,
            display: p.display.clone(),
            crossovers: Default::default(),
            frequencies: (0.0, 0.0),
            envelopes: Default::default(),
            peaks: Default::default(),
        }
    }

    fn prepare(&mut self, sr: f32) {
        self.sr = sr;
        self.display.sample_rate.store(sr, Ordering::Relaxed);
        self.reset();
    }

    fn reset(&mut self) {
        self.crossovers = Default::default();
        self.frequencies = (0.0, 0.0);
        self.envelopes = Default::default();
        self.peaks = Default::default();
        // The window should show silence, not the last thing that played.
        self.display.pre.push(&[0.0; FFT_SIZE]);
        self.display.post.push(&[0.0; FFT_SIZE]);
        for meter in &self.display.meters {
            meter.peak.store(0.0, Ordering::Relaxed);
            meter.reduction_db.store(0.0, Ordering::Relaxed);
        }
    }

    fn process(&mut self, p: &MultibandParams, buf: &mut [f32]) {
        self.run(p, &mut [buf]);
    }

    fn process_stereo(&mut self, p: &MultibandParams, left: &mut [f32], right: &mut [f32]) {
        self.run(p, &mut [left, right]);
    }

    fn panel(ui: &mut Ui, setter: &ParamSetter, p: &MultibandParams) {
        graph::show(ui, setter, p, vec2(ui.available_width(), 370.0));
        ui.add_space(8.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = COLUMN_GAP;
            for (b, band) in p.bands.iter().enumerate() {
                ui.vertical(|ui| {
                    ui.set_width(COLUMN_WIDTH);
                    meter(ui, BAND_NAMES[b], &p.display.meters[b], band.threshold.value());
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        for (param, label) in [
                            (&band.threshold, "Threshold"),
                            (&band.ratio, "Ratio"),
                            (&band.attack, "Attack"),
                            (&band.release, "Release"),
                            (&band.gain, "Gain"),
                        ] {
                            labeled_knob(ui, setter, param, label, KNOB, band_color(b));
                        }
                    });
                });
            }
        });
    }
}

/// The band's level against its threshold, and below it the gain reduction.
fn meter(ui: &mut Ui, name: &str, meter: &Meter, threshold_db: f32) {
    let reduction = meter.reduction_db.load(Ordering::Relaxed);
    ui.horizontal(|ui| {
        ui.label(RichText::new(name).strong().color(TEXT));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(format!("{:.1} dB", 0.0 - reduction)).monospace().color(TEXT_DIM));
        });
    });
    let (rect, _) = ui.allocate_exact_size(vec2(COLUMN_WIDTH, 18.0), Sense::hover());
    let painter = ui.painter();
    let x = |db: f32| rect.left() + rect.width() * ((db + 60.0) / 60.0).clamp(0.0, 1.0);

    let level = Rect::from_min_size(rect.min, vec2(rect.width(), 9.0));
    painter.rect_filled(level, 2.0, TRACK);
    let peak_db = util::gain_to_db(meter.peak.load(Ordering::Relaxed));
    painter.rect_filled(level.with_max_x(x(peak_db)), 2.0, Color32::from_rgb(80, 200, 120));
    let tick = pos2(x(threshold_db), level.center().y);
    painter.rect_filled(Rect::from_center_size(tick, vec2(2.0, 13.0)), 0.0, Color32::WHITE);

    // Grows leftwards, 24 dB full scale.
    let bar = Rect::from_min_max(pos2(rect.left(), level.bottom() + 4.0), rect.max);
    painter.rect_filled(bar, 2.0, TRACK);
    let width = bar.width() * (reduction / 24.0).clamp(0.0, 1.0);
    painter.rect_filled(bar.with_min_x(bar.right() - width), 2.0, Multiband::ACCENT);
}

nih_export_clap!(Pedal<Multiband>);
nih_export_vst3!(Pedal<Multiband>);

#[cfg(test)]
mod tests {
    use super::*;
    use pedal::testing::{self, SR};

    fn sine(freq: f32, amplitude: f32) -> Vec<f32> {
        (0..SR as usize).map(|i| amplitude * (std::f32::consts::TAU * freq * i as f32 / SR).sin()).collect()
    }

    /// Level of a sine in dBFS (0 = full-scale peak), once settled.
    fn level_db(x: &[f32]) -> f32 {
        let x = &x[x.len() / 2..];
        util::gain_to_db((2.0 * x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32).sqrt())
    }

    #[test]
    fn flat_below_threshold() {
        let p = testing::params::<Multiband>();
        for freq in [40.0, 100.0, 200.0, 400.0, 1000.0, 2500.0, 5000.0, 12_000.0] {
            let out = level_db(&testing::run::<Multiband>(&p, &sine(freq, 0.01)));
            assert!((out + 40.0).abs() < 0.1, "{freq} Hz: {out} dB");
        }
    }

    #[test]
    fn graph_shows_the_applied_gain() {
        let p = testing::params::<Multiband>();
        let gains = [2.0, 0.5, 3.0];
        for (band, gain) in p.bands.iter().zip(gains) {
            band.gain.smoothed.reset(gain);
        }
        for freq in [40.0, 150.0, 200.0, 300.0, 700.0, 2000.0, 2500.0, 4000.0, 12_000.0, 20_000.0] {
            let heard = level_db(&testing::run::<Multiband>(&p, &sine(freq, 0.01))) + 40.0;
            let drawn = util::gain_to_db(graph::response(freq, SR, [200.0, 2500.0], gains));
            assert!((heard - drawn).abs() < 0.1, "{freq} Hz: heard {heard} dB, drawn {drawn} dB");
        }
    }

    #[test]
    fn compresses_by_the_ratio() {
        // Full scale is 18 dB over the default threshold; at 3:1 a third remains.
        let p = testing::params::<Multiband>();
        for freq in [60.0, 700.0, 9000.0] {
            let out = level_db(&testing::run::<Multiband>(&p, &sine(freq, 1.0)));
            assert!((out - (-18.0 + 18.0 / 3.0)).abs() < 0.7, "{freq} Hz: {out} dB");
        }
    }

    #[test]
    fn stereo_channels_are_linked() {
        let p = testing::params::<Multiband>();
        let mut effect = Multiband::new(&p);
        effect.prepare(SR);
        let (mut left, mut right) = (sine(700.0, 0.5), sine(700.0, 0.05));
        for (l, r) in left.chunks_mut(64).zip(right.chunks_mut(64)) {
            effect.process_stereo(&p, l, r);
        }
        let (left, right) = (level_db(&left), level_db(&right));
        assert!(left < -12.0, "not compressed: {left} dB");
        assert!((left - right - 20.0).abs() < 0.1, "balance moved: {left} / {right} dB");
    }

    #[test]
    fn loud_lows_do_not_duck_the_highs() {
        let p = testing::params::<Multiband>();
        let highs = testing::run::<Multiband>(&p, &sine(8000.0, 0.03));
        let mix: Vec<f32> = sine(8000.0, 0.03).iter().zip(sine(60.0, 0.6)).map(|(h, l)| h + l).collect();
        let lows = testing::run::<Multiband>(&p, &sine(60.0, 0.6));
        let mixed = testing::run::<Multiband>(&p, &mix);
        let left: Vec<f32> = mixed.iter().zip(&lows).map(|(m, l)| m - l).collect();
        assert!((level_db(&left) - level_db(&highs)).abs() < 0.2);
    }
}
