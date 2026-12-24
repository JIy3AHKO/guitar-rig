//! Chromatic tuner.
//!
//! The input is band-limited and decimated to ~12 kHz, then analysed ~20 times
//! a second. The detected frequency is published lock-free to the GUI.

use nih_plug::prelude::*;
use pedal::egui::{pos2, vec2, Align2, Color32, FontId, Id, Rect, Sense, Stroke, Ui};
use pedal::filters::{Biquad, BiquadCoefs};
use pedal::pitch::{detect_pitch, note_for_frequency, FRAME_LEN};
use pedal::widgets::{knob, toggle, TEXT_DIM};
use pedal::{Effect, Pedal};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

const TARGET_RATE: f32 = 12_000.0;
const HOP: usize = 512;
const MIN_FREQ: f32 = 60.0;
const MAX_FREQ: f32 = 1200.0;
/// How long the display holds the last note.
const HOLD_SECONDS: f64 = 0.8;

/// Shared tuner result. A frequency of 0 means "no pitch detected".
#[derive(Default)]
struct TunerReadout {
    freq_bits: AtomicU32,
}

impl TunerReadout {
    fn frequency(&self) -> f32 {
        f32::from_bits(self.freq_bits.load(Ordering::Relaxed))
    }

    fn set_frequency(&self, f: f32) {
        self.freq_bits.store(f.to_bits(), Ordering::Relaxed);
    }
}

#[derive(Params)]
pub struct TunerParams {
    #[id = "mute"]
    mute: BoolParam,
    #[id = "reference"]
    reference: FloatParam,
    readout: Arc<TunerReadout>,
}

impl Default for TunerParams {
    fn default() -> Self {
        Self {
            mute: BoolParam::new("Mute", false),
            reference: FloatParam::new("Reference", 440.0, FloatRange::Linear { min: 430.0, max: 450.0 })
                .with_step_size(0.5)
                .with_unit(" Hz")
                .with_value_to_string(formatters::v2s_f32_rounded(1)),
            readout: Arc::default(),
        }
    }
}

pub struct Tuner {
    readout: Arc<TunerReadout>,
    decimation: usize,
    decim_counter: usize,
    rate: f32,
    aa: [Biquad; 3],
    ring: Box<[f32; FRAME_LEN]>,
    ring_pos: usize,
    since_analysis: usize,
    // Scratch buffers, preallocated so analysis never allocates.
    frame: Box<[f32; FRAME_LEN]>,
    diff: Box<[f32; FRAME_LEN]>,
}

impl Tuner {
    fn detect(&mut self) -> Option<f32> {
        // Unroll the ring buffer, oldest sample first.
        for i in 0..FRAME_LEN {
            self.frame[i] = self.ring[(self.ring_pos + i) % FRAME_LEN];
        }
        detect_pitch(&self.frame[..], &mut self.diff[..], self.rate, MIN_FREQ, MAX_FREQ)
    }
}

impl Effect for Tuner {
    type Params = TunerParams;

    const NAME: &'static str = "pedanT Tuner";
    const CLAP_ID: &'static str = "com.andrewluzan.pedant.tuner";
    const VST3_ID: [u8; 16] = *b"pedanTTuner_____";
    const CLAP_FEATURE: ClapFeature = ClapFeature::Analyzer;
    const VST3_CATEGORY: Vst3SubCategory = Vst3SubCategory::Analyzer;
    const ACCENT: Color32 = Color32::from_rgb(38, 140, 140);
    const WINDOW_WIDTH: u32 = 650;

    fn new(p: &TunerParams) -> Self {
        Self {
            readout: p.readout.clone(),
            decimation: 4,
            decim_counter: 0,
            rate: TARGET_RATE,
            aa: [Biquad::default(); 3],
            ring: Box::new([0.0; FRAME_LEN]),
            ring_pos: 0,
            since_analysis: 0,
            frame: Box::new([0.0; FRAME_LEN]),
            diff: Box::new([0.0; FRAME_LEN]),
        }
    }

    fn prepare(&mut self, sr: f32) {
        self.decimation = ((sr / TARGET_RATE).round() as usize).max(1);
        self.rate = sr / self.decimation as f32;
        let cutoff = (self.rate * 0.4).min(4000.0);
        self.aa = [
            Biquad::new(BiquadCoefs::highpass(sr, 40.0, 0.707)),
            Biquad::new(BiquadCoefs::lowpass(sr, cutoff, 0.54)),
            Biquad::new(BiquadCoefs::lowpass(sr, cutoff, 1.31)),
        ];
        self.reset();
    }

    fn reset(&mut self) {
        self.aa.iter_mut().for_each(Biquad::reset);
        self.ring.fill(0.0);
        self.ring_pos = 0;
        self.decim_counter = 0;
        self.since_analysis = 0;
        self.readout.set_frequency(0.0);
    }

    /// Analyses the signal and outputs silence, which is only heard when muted.
    fn process(&mut self, _: &TunerParams, buf: &mut [f32]) {
        for s in buf {
            let mut x = std::mem::take(s);
            for f in self.aa.iter_mut() {
                x = f.process(x);
            }
            self.decim_counter += 1;
            if self.decim_counter < self.decimation {
                continue;
            }
            self.decim_counter = 0;
            self.ring[self.ring_pos] = x;
            self.ring_pos = (self.ring_pos + 1) % FRAME_LEN;
            self.since_analysis += 1;
            if self.since_analysis >= HOP {
                self.since_analysis = 0;
                let f = self.detect();
                self.readout.set_frequency(f.unwrap_or(0.0));
            }
        }
    }

    fn audible(p: &TunerParams) -> bool {
        p.mute.value()
    }

    fn panel(ui: &mut Ui, setter: &ParamSetter, p: &TunerParams) {
        ui.horizontal(|ui| {
            display(ui, p);
            ui.add_space(8.0);
            ui.vertical(|ui| {
                knob(ui, setter, &p.reference, 60.0, Self::ACCENT);
                ui.add_space(6.0);
                toggle(ui, setter, &p.mute, "Mute", Self::ACCENT);
            });
        });
    }
}

/// The detected frequency, smoothed for display and held for a moment.
fn displayed_frequency(ui: &Ui, detected: f32) -> Option<f32> {
    let id = Id::new("tuner_display");
    let now = ui.input(|i| i.time);
    let (mut freq, mut last_seen): (f32, f64) = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    if detected > 0.0 {
        // Jump on note changes, otherwise smooth the needle.
        let jumped = freq <= 0.0 || (detected / freq).log2().abs() > 1.0 / 24.0;
        freq = if jumped { detected } else { freq + (detected - freq) * 0.3 };
        last_seen = now;
    } else if now - last_seen > HOLD_SECONDS {
        freq = 0.0;
    }
    ui.data_mut(|d| d.insert_temp(id, (freq, last_seen)));
    (freq > 0.0).then_some(freq)
}

fn cents_color(cents: f32) -> Color32 {
    if cents.abs() < 3.0 {
        Color32::from_rgb(80, 230, 120)
    } else if cents.abs() < 15.0 {
        Color32::from_rgb(230, 200, 70)
    } else {
        Color32::from_rgb(240, 80, 60)
    }
}

fn display(ui: &mut Ui, p: &TunerParams) {
    let (rect, _) = ui.allocate_exact_size(vec2(520.0, 150.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 8.0, Color32::from_rgb(12, 18, 18));

    // Cents scale -50 .. +50.
    let scale = Rect::from_min_max(pos2(rect.left() + 30.0, rect.top() + 82.0), pos2(rect.right() - 30.0, rect.top() + 112.0));
    for c in (-50..=50).step_by(10) {
        let x = scale.left() + scale.width() * (c as f32 + 50.0) / 100.0;
        let h = if c == 0 { 30.0 } else if c % 50 == 0 { 20.0 } else { 12.0 };
        painter.line_segment(
            [pos2(x, scale.center().y - h / 2.0), pos2(x, scale.center().y + h / 2.0)],
            Stroke::new(if c == 0 { 2.0 } else { 1.0 }, Color32::from_gray(if c == 0 { 200 } else { 90 })),
        );
    }
    let in_tune = Rect::from_center_size(scale.center(), vec2(scale.width() * 0.06, scale.height()));
    painter.rect_filled(in_tune, 3.0, Color32::from_rgba_unmultiplied(80, 230, 120, 30));

    let (note, color, footer) = match displayed_frequency(ui, p.readout.frequency()) {
        Some(freq) => {
            let (note, octave, cents) = note_for_frequency(freq, p.reference.value());
            let color = cents_color(cents);
            let x = scale.left() + scale.width() * (cents.clamp(-50.0, 50.0) + 50.0) / 100.0;
            painter.line_segment([pos2(x, scale.top() - 6.0), pos2(x, scale.bottom() + 6.0)], Stroke::new(4.0, color));
            (format!("{note}{octave}"), color, format!("{cents:+.1} cents   ·   {freq:.2} Hz"))
        }
        None => ("—".to_owned(), Color32::from_gray(80), "Play a single note".to_owned()),
    };
    painter.text(pos2(rect.center().x, rect.top() + 40.0), Align2::CENTER_CENTER, note, FontId::proportional(40.0), color);
    painter.text(pos2(rect.center().x, rect.bottom() - 16.0), Align2::CENTER_CENTER, footer, FontId::monospace(13.0), TEXT_DIM);
}

nih_export_clap!(Pedal<Tuner>);
nih_export_vst3!(Pedal<Tuner>);

#[cfg(test)]
mod tests {
    use super::*;

    fn detect(signal: &[f32], sr: f32) -> f32 {
        let p = TunerParams::default();
        let mut tuner = Tuner::new(&p);
        tuner.prepare(sr);
        tuner.process(&p, &mut signal.to_vec());
        p.readout.frequency()
    }

    #[test]
    fn detects_open_strings() {
        for (f, sr) in [(82.41, 48_000.0), (110.0, 44_100.0), (196.0, 96_000.0), (329.63, 48_000.0)] {
            // Guitar-like tone: fundamental plus strong harmonics.
            let signal: Vec<f32> = (0..(sr as usize))
                .map(|i| {
                    let w = 2.0 * std::f32::consts::PI * f * i as f32 / sr;
                    0.3 * w.sin() + 0.25 * (2.0 * w).sin() + 0.15 * (3.0 * w).sin()
                })
                .collect();
            let detected = detect(&signal, sr);
            let cents = 1200.0 * (detected / f).log2();
            assert!(cents.abs() < 3.0, "f={f} sr={sr} detected={detected} ({cents} cents)");
        }
    }

    #[test]
    fn silence_gives_no_pitch() {
        assert_eq!(detect(&vec![0.0; 48_000], 48_000.0), 0.0);
    }
}
