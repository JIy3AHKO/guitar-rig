//! A 24-band zero-latency parametric equalizer with a real-time
//! spectrum analyzer.

use nih_plug::prelude::*;
use std::num::NonZeroU32;
use std::sync::atomic::Ordering;
use std::sync::Arc;

mod analyzer;
mod editor;
mod filter;
mod params;

use analyzer::Shared;
use filter::{design_solo, BandDesign, Cascade, CascadeState, FilterType, Placement};
use params::{EqParams, NUM_BANDS};

/// Coefficients follow smoothed parameters at this granularity.
const BLOCK: usize = 32;

#[derive(Default)]
struct BandDsp {
    design: Option<BandDesign>,
    cascade: Cascade,
    /// Per-channel state (L/R, or M/S for mid/side bands).
    state: [CascadeState; 2],
    placement: Placement,
    active: bool,
}

impl BandDsp {
    fn reset(&mut self) {
        self.state.iter_mut().for_each(CascadeState::reset);
    }
}

#[derive(Default)]
struct SoloDsp {
    key: Option<(FilterType, f32, f32)>,
    cascade: Cascade,
    state: [CascadeState; 2],
}

pub struct Equalizer {
    params: Arc<EqParams>,
    shared: Arc<Shared>,
    sample_rate: f32,
    bands: Vec<BandDsp>,
    solo: SoloDsp,
    meter_l: f32,
    meter_r: f32,
}

impl Default for Equalizer {
    fn default() -> Self {
        Self {
            params: Arc::new(EqParams::default()),
            shared: Arc::new(Shared::default()),
            sample_rate: 48_000.0,
            bands: (0..NUM_BANDS).map(|_| BandDsp::default()).collect(),
            solo: SoloDsp::default(),
            meter_l: 0.0,
            meter_r: 0.0,
        }
    }
}

impl Equalizer {
    /// Refresh band designs from the smoothed parameters for the next `len` samples.
    fn update_bands(&mut self, len: usize) {
        let fs = self.sample_rate as f64;
        let gain_scale = self.params.gain_scale.value();
        for (bp, dsp) in self.params.bands.iter().zip(self.bands.iter_mut()) {
            let freq = bp.freq.smoothed.next_step(len as u32);
            let gain = bp.gain.smoothed.next_step(len as u32);
            let q = bp.q.smoothed.next_step(len as u32);
            if !bp.is_active() {
                if dsp.active {
                    dsp.active = false;
                    dsp.reset();
                }
                continue;
            }
            let design = BandDesign {
                filter_type: bp.filter_type.value(),
                slope: bp.slope.value(),
                freq,
                gain_db: gain * gain_scale,
                q,
            };
            if dsp.design != Some(design) {
                dsp.cascade = design.design(fs);
                dsp.design = Some(design);
            }
            dsp.placement = bp.placement.value();
            if !dsp.active {
                dsp.reset();
                dsp.active = true;
            }
        }
    }

    fn process_bands(&mut self, l: &mut [f64], r: &mut [f64], stereo: bool) {
        process_bands(&mut self.bands, l, r, stereo);
    }

    /// Returns true if a band is being soloed (and applies the solo filter).
    fn process_solo(&mut self, l: &mut [f64], r: &mut [f64], stereo: bool) -> bool {
        let idx = self.shared.solo_band.load(Ordering::Relaxed);
        let Some(bp) = usize::try_from(idx).ok().and_then(|i| self.params.bands.get(i)) else {
            self.solo.key = None;
            return false;
        };
        if !bp.used.value() {
            return false;
        }
        let key = (bp.filter_type.value(), bp.freq.value(), bp.q.value());
        if self.solo.key != Some(key) {
            if self.solo.key.is_none() {
                self.solo.state.iter_mut().for_each(CascadeState::reset);
            }
            self.solo.cascade = design_solo(key.0, key.1, key.2, self.sample_rate as f64);
            self.solo.key = Some(key);
        }
        self.solo.state[0].process(&self.solo.cascade, l);
        if stereo {
            self.solo.state[1].process(&self.solo.cascade, r);
        }
        true
    }
}

/// Run all active bands. Left/Right/Stereo bands run first on L/R; Mid/Side
/// bands then run on the M/S-encoded signal.
fn process_bands(bands: &mut [BandDsp], l: &mut [f64], r: &mut [f64], stereo: bool) {
    let mut any_mid_side = false;
    for dsp in bands.iter_mut().filter(|b| b.active) {
        let [s0, s1] = &mut dsp.state;
        match dsp.placement {
            Placement::Stereo => {
                s0.process(&dsp.cascade, l);
                if stereo {
                    s1.process(&dsp.cascade, r);
                }
            }
            Placement::Left => s0.process(&dsp.cascade, l),
            Placement::Right if stereo => s1.process(&dsp.cascade, r),
            // In mono, "Mid" is the whole signal and "Side" is silent.
            Placement::Mid if !stereo => s0.process(&dsp.cascade, l),
            Placement::Mid | Placement::Side => any_mid_side |= stereo,
            Placement::Right => {}
        }
    }
    if !any_mid_side {
        return;
    }
    for (a, b) in l.iter_mut().zip(r.iter_mut()) {
        let (m, s) = ((*a + *b) * 0.5, (*a - *b) * 0.5);
        *a = m;
        *b = s;
    }
    for dsp in bands.iter_mut().filter(|b| b.active) {
        let [s0, s1] = &mut dsp.state;
        match dsp.placement {
            Placement::Mid => s0.process(&dsp.cascade, l),
            Placement::Side => s1.process(&dsp.cascade, r),
            _ => {}
        }
    }
    for (a, b) in l.iter_mut().zip(r.iter_mut()) {
        let (m, s) = (*a, *b);
        *a = m + s;
        *b = m - s;
    }
}

impl Plugin for Equalizer {
    const NAME: &'static str = "pedanT EQ";
    const VENDOR: &'static str = "Andrew Luzan";
    const URL: &'static str = "";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(2),
            main_output_channels: NonZeroU32::new(2),
            ..AudioIOLayout::const_default()
        },
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(1),
            main_output_channels: NonZeroU32::new(1),
            ..AudioIOLayout::const_default()
        },
    ];

    const MIDI_INPUT: MidiConfig = MidiConfig::None;
    const SAMPLE_ACCURATE_AUTOMATION: bool = false;

    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        editor::create(self.params.clone(), self.shared.clone())
    }

    fn initialize(
        &mut self,
        _layout: &AudioIOLayout,
        buffer_config: &BufferConfig,
        _context: &mut impl InitContext<Self>,
    ) -> bool {
        self.sample_rate = buffer_config.sample_rate;
        self.shared.sample_rate.store(self.sample_rate.to_bits(), Ordering::Relaxed);
        // Force redesign at the new sample rate.
        self.bands.iter_mut().for_each(|b| b.design = None);
        self.solo.key = None;
        true
    }

    fn reset(&mut self) {
        self.bands.iter_mut().for_each(BandDsp::reset);
        self.solo.state.iter_mut().for_each(CascadeState::reset);
        self.meter_l = 0.0;
        self.meter_r = 0.0;
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        _aux: &mut AuxiliaryBuffers,
        _context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        let params = self.params.clone();
        let shared = self.shared.clone();
        let channels = buffer.as_slice();
        if channels.is_empty() {
            return ProcessStatus::Normal;
        }
        let stereo = channels.len() >= 2;
        let num_samples = channels[0].len();
        let feed_analyzer = params.editor_state.is_open();
        let bypass = params.bypass.value();
        let delta = params.delta.value();
        let meter_decay = (-(BLOCK as f32) / (0.3 * self.sample_rate)).exp();

        let mut pos = 0;
        while pos < num_samples {
            let len = BLOCK.min(num_samples - pos);
            let mut l = [0.0f64; BLOCK];
            let mut r = [0.0f64; BLOCK];
            let (l, r) = (&mut l[..len], &mut r[..len]);
            for i in 0..len {
                l[i] = channels[0][pos + i] as f64;
                r[i] = if stereo { channels[1][pos + i] as f64 } else { l[i] };
            }
            let mut dry_l = [0.0f64; BLOCK];
            let mut dry_r = [0.0f64; BLOCK];
            dry_l[..len].copy_from_slice(l);
            dry_r[..len].copy_from_slice(r);

            self.update_bands(len);

            if !bypass {
                let mut solo_l = dry_l;
                let mut solo_r = dry_r;
                if self.process_solo(&mut solo_l[..len], &mut solo_r[..len], stereo) {
                    // Keep the EQ running so there's no glitch when solo ends.
                    self.process_bands(l, r, stereo);
                    l.copy_from_slice(&solo_l[..len]);
                    r.copy_from_slice(&solo_r[..len]);
                } else {
                    self.process_bands(l, r, stereo);
                    if delta {
                        for i in 0..len {
                            l[i] -= dry_l[i];
                            r[i] -= dry_r[i];
                        }
                    }
                }
            }

            let mut pre = [0.0f32; BLOCK];
            let mut post = [0.0f32; BLOCK];
            let (mut peak_l, mut peak_r) = (0.0f32, 0.0f32);
            for i in 0..len {
                let g = util::db_to_gain(params.output_gain.smoothed.next());
                let out_l = (l[i] as f32) * g;
                let out_r = (r[i] as f32) * g;
                let out_l = if out_l.is_finite() { out_l } else { 0.0 };
                let out_r = if out_r.is_finite() { out_r } else { 0.0 };
                channels[0][pos + i] = out_l;
                if stereo {
                    channels[1][pos + i] = out_r;
                }
                peak_l = peak_l.max(out_l.abs());
                peak_r = peak_r.max(out_r.abs());
                pre[i] = ((dry_l[i] + dry_r[i]) * 0.5) as f32;
                post[i] = (out_l + out_r) * 0.5;
            }
            self.meter_l = peak_l.max(self.meter_l * meter_decay);
            self.meter_r = (if stereo { peak_r } else { peak_l }).max(self.meter_r * meter_decay);

            if feed_analyzer {
                shared.pre.push(&pre[..len]);
                shared.post.push(&post[..len]);
            }
            pos += len;
        }

        shared.meter_l.set(self.meter_l);
        shared.meter_r.set(self.meter_r);
        ProcessStatus::Normal
    }
}

impl ClapPlugin for Equalizer {
    const CLAP_ID: &'static str = "com.andrewluzan.pedant.eq";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("24-band parametric equalizer with spectrum analyzer");
    const CLAP_MANUAL_URL: Option<&'static str> = None;
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] =
        &[ClapFeature::AudioEffect, ClapFeature::Stereo, ClapFeature::Mono, ClapFeature::Equalizer];
}

impl Vst3Plugin for Equalizer {
    const VST3_CLASS_ID: [u8; 16] = *b"pedanTEQ________";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx, Vst3SubCategory::Eq];
}

nih_export_clap!(Equalizer);
nih_export_vst3!(Equalizer);

#[cfg(test)]
mod tests {
    use super::*;
    use filter::Slope;

    fn band(placement: Placement, ft: FilterType, freq: f32, gain_db: f32) -> BandDsp {
        let design = BandDesign { filter_type: ft, slope: Slope::Db24, freq, gain_db, q: 1.0 };
        BandDsp {
            design: Some(design),
            cascade: design.design(48_000.0),
            state: Default::default(),
            placement,
            active: true,
        }
    }

    fn sine(freq: f64, amp: f64, n: usize) -> Vec<f64> {
        (0..n).map(|i| amp * (2.0 * std::f64::consts::PI * freq * i as f64 / 48_000.0).sin()).collect()
    }

    fn peak_db(x: &[f64]) -> f64 {
        20.0 * x[x.len() / 2..].iter().fold(0.0f64, |m, v| m.max(v.abs())).log10()
    }

    fn run(bands: &mut [BandDsp], l: &mut [f64], r: &mut [f64]) {
        for (cl, cr) in l.chunks_mut(BLOCK).zip(r.chunks_mut(BLOCK)) {
            process_bands(bands, cl, cr, true);
        }
    }

    #[test]
    fn left_band_only_affects_left() {
        let mut bands = vec![band(Placement::Left, FilterType::Bell, 1000.0, -12.0)];
        let (mut l, mut r) = (sine(1000.0, 0.5, 48_000), sine(1000.0, 0.5, 48_000));
        run(&mut bands, &mut l, &mut r);
        assert!((peak_db(&l) - (-6.02 - 12.0)).abs() < 0.2, "L {}", peak_db(&l));
        assert!((peak_db(&r) + 6.02).abs() < 0.05, "R {}", peak_db(&r));
    }

    #[test]
    fn side_band_leaves_mono_content_untouched() {
        // Identical L/R = pure mid. A side cut must not change it.
        let mut bands = vec![band(Placement::Side, FilterType::Bell, 1000.0, -20.0)];
        let (mut l, mut r) = (sine(1000.0, 0.5, 48_000), sine(1000.0, 0.5, 48_000));
        run(&mut bands, &mut l, &mut r);
        assert!((peak_db(&l) + 6.02).abs() < 0.05);
        assert!((peak_db(&r) + 6.02).abs() < 0.05);

        // Opposite-polarity L/R = pure side: now it is cut.
        let mut bands = vec![band(Placement::Side, FilterType::Bell, 1000.0, -20.0)];
        let mut l = sine(1000.0, 0.5, 48_000);
        let mut r: Vec<f64> = l.iter().map(|v| -v).collect();
        run(&mut bands, &mut l, &mut r);
        assert!((peak_db(&l) - (-6.02 - 20.0)).abs() < 0.3, "side L {}", peak_db(&l));
    }

    #[test]
    fn stacked_bands_add_in_db() {
        let mut bands = vec![
            band(Placement::Stereo, FilterType::Bell, 1000.0, 6.0),
            band(Placement::Mid, FilterType::Bell, 1000.0, 3.0),
            band(Placement::Stereo, FilterType::LowCut, 100.0, 0.0),
        ];
        let (mut l, mut r) = (sine(1000.0, 0.25, 48_000), sine(1000.0, 0.25, 48_000));
        run(&mut bands, &mut l, &mut r);
        let expected = 20.0 * 0.25f64.log10() + 9.0;
        assert!((peak_db(&l) - expected).abs() < 0.2, "{} vs {expected}", peak_db(&l));
    }
}
