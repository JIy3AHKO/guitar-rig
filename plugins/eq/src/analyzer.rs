//! Spectrum analyzer.
//!
//! The audio thread pushes mono-summed samples into lock-free ring buffers;
//! the GUI thread snapshots the most recent samples and runs the FFT, so the
//! audio thread never does more than a few atomic stores per sample.

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;

pub const FFT_SIZE: usize = 8192;
const RING_SIZE: usize = FFT_SIZE * 2;

pub struct Ring {
    data: Box<[AtomicU32]>,
    pos: AtomicUsize,
}

impl Default for Ring {
    fn default() -> Self {
        Self { data: (0..RING_SIZE).map(|_| AtomicU32::new(0)).collect(), pos: AtomicUsize::new(0) }
    }
}

impl Ring {
    /// Audio thread: append samples.
    pub fn push(&self, samples: &[f32]) {
        let mut p = self.pos.load(Ordering::Relaxed);
        for &s in samples {
            self.data[p % RING_SIZE].store(s.to_bits(), Ordering::Relaxed);
            p = p.wrapping_add(1);
        }
        self.pos.store(p, Ordering::Release);
    }

    /// GUI thread: copy the most recent `out.len()` samples, oldest first.
    pub fn snapshot(&self, out: &mut [f32]) {
        let end = self.pos.load(Ordering::Acquire);
        let n = out.len().min(RING_SIZE);
        let start = end.wrapping_sub(n);
        for (i, o) in out.iter_mut().take(n).enumerate() {
            *o = f32::from_bits(self.data[start.wrapping_add(i) % RING_SIZE].load(Ordering::Relaxed));
        }
    }
}

/// Peak meter shared with the GUI.
#[derive(Default)]
pub struct Meter(AtomicU32);

impl Meter {
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
    pub fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Ordering::Relaxed);
    }
}

/// State shared between the audio thread and the GUI.
pub struct Shared {
    pub pre: Ring,
    pub post: Ring,
    pub sample_rate: AtomicU32,
    pub meter_l: Meter,
    pub meter_r: Meter,
    /// Band index being soloed (auditioned) from the GUI, or -1.
    pub solo_band: std::sync::atomic::AtomicI32,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            pre: Ring::default(),
            post: Ring::default(),
            sample_rate: AtomicU32::new(48_000f32.to_bits()),
            meter_l: Meter::default(),
            meter_r: Meter::default(),
            solo_band: std::sync::atomic::AtomicI32::new(-1),
        }
    }
}

impl Shared {
    pub fn sample_rate(&self) -> f32 {
        f32::from_bits(self.sample_rate.load(Ordering::Relaxed))
    }
}

/// GUI-side FFT analysis producing a smoothed, display-ready spectrum.
pub struct Spectrum {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    window_sum: f32,
    input: Vec<f32>,
    output: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    bins_db: Vec<f32>,
    /// Smoothed display values, one per requested column.
    pub columns: Vec<f32>,
}

impl Default for Spectrum {
    fn default() -> Self {
        let mut planner = RealFftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(FFT_SIZE);
        // 4-term Blackman-Harris: low leakage so the noise floor looks clean.
        let window: Vec<f32> = (0..FFT_SIZE)
            .map(|i| {
                let x = 2.0 * std::f32::consts::PI * i as f32 / FFT_SIZE as f32;
                0.35875 - 0.48829 * x.cos() + 0.14128 * (2.0 * x).cos() - 0.01168 * (3.0 * x).cos()
            })
            .collect();
        let window_sum = window.iter().sum();
        Self {
            input: fft.make_input_vec(),
            output: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            fft,
            window,
            window_sum,
            bins_db: vec![-200.0; FFT_SIZE / 2 + 1],
            columns: Vec::new(),
        }
    }
}

/// Display tilt in dB/octave (pivot 1 kHz), so pink-ish music looks flat.
pub const TILT_DB_PER_OCT: f32 = 4.5;

impl Spectrum {
    /// Analyse the latest samples in `ring` and update `columns` (dB, tilted),
    /// one value per frequency in `column_freqs`. `dt` is the frame time.
    pub fn update(&mut self, ring: &Ring, sample_rate: f32, column_freqs: &[f32], dt: f32) {
        ring.snapshot(&mut self.input);
        for (x, w) in self.input.iter_mut().zip(self.window.iter()) {
            *x *= w;
        }
        if self.fft.process_with_scratch(&mut self.input, &mut self.output, &mut self.scratch).is_err() {
            return;
        }
        let norm = 2.0 / self.window_sum;
        for (db, c) in self.bins_db.iter_mut().zip(self.output.iter()) {
            let mag = c.norm() * norm;
            *db = 20.0 * mag.max(1e-10).log10();
        }

        if self.columns.len() != column_freqs.len() {
            self.columns = vec![-150.0; column_freqs.len()];
        }
        let bin_hz = sample_rate / FFT_SIZE as f32;
        let last_bin = FFT_SIZE / 2;
        let release = 1.0 - (-dt / 0.35).exp();

        // Target level per column: the peak bin it covers (keeps tones at their
        // true level), or interpolation when a column is narrower than a bin.
        let targets: Vec<f32> = column_freqs
            .iter()
            .enumerate()
            .map(|(i, &f)| {
                let lo = if i > 0 { (column_freqs[i - 1] * f).sqrt() } else { f };
                let hi = if i + 1 < column_freqs.len() { (column_freqs[i + 1] * f).sqrt() } else { f };
                let (blo, bhi) = (lo / bin_hz, hi / bin_hz);
                if f / bin_hz >= last_bin as f32 {
                    -150.0
                } else if bhi.floor() > blo.ceil() {
                    let a = blo.ceil() as usize;
                    let b = (bhi.floor() as usize).min(last_bin);
                    self.bins_db[a..=b].iter().copied().fold(-200.0f32, f32::max)
                } else {
                    let pos = f / bin_hz;
                    let i0 = pos.floor() as usize;
                    let i1 = (i0 + 1).min(last_bin);
                    let frac = pos - i0 as f32;
                    self.bins_db[i0] + (self.bins_db[i1] - self.bins_db[i0]) * frac
                }
            })
            .collect();
        for (i, &f) in column_freqs.iter().enumerate() {
            let target = targets[i] + TILT_DB_PER_OCT * (f / 1000.0).log2();
            let c = &mut self.columns[i];
            *c = if target > *c { *c + (target - *c) * 0.7 } else { *c + (target - *c) * release };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sine_peak_reads_correct_level() {
        let ring = Ring::default();
        let sr = 48_000.0;
        let f = 1000.0;
        let sig: Vec<f32> = (0..FFT_SIZE * 2)
            .map(|i| 0.5 * (2.0 * std::f32::consts::PI * f * i as f32 / sr).sin())
            .collect();
        ring.push(&sig);
        let mut s = Spectrum::default();
        let freqs: Vec<f32> = (0..200).map(|i| 20.0 * 1000f32.powf(i as f32 / 199.0)).collect();
        for _ in 0..30 {
            s.update(&ring, sr, &freqs, 1.0 / 60.0);
        }
        let peak = s.columns.iter().copied().fold(-200.0, f32::max);
        // 0.5 amplitude = -6 dBFS, tilt is 0 at 1 kHz.
        assert!((peak + 6.02).abs() < 0.5, "peak {peak}");
    }
}
