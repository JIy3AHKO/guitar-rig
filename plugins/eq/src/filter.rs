//! Filter design and processing.
//!
//! Every band is designed as an analog prototype (cascade of 1st/2nd order
//! sections) which is then converted to digital biquads with a *magnitude
//! matched* method: poles are mapped exactly (impulse invariance) and the
//! numerator is solved so the digital magnitude equals the analog one at DC,
//! Nyquist and the band's centre frequency. Unlike the bilinear transform this
//! does not "cramp" responses near Nyquist, so a 15 kHz bell at 44.1 kHz still
//! has the shape you asked for — with zero latency.

use nih_plug::prelude::Enum;
use std::f64::consts::PI;

/// Maximum number of biquads per band (96 dB/oct = 16th order = 8 biquads).
pub const MAX_SECTIONS: usize = 8;

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterType {
    #[name = "Bell"]
    Bell,
    #[name = "Low Shelf"]
    LowShelf,
    #[name = "Low Cut"]
    LowCut,
    #[name = "High Shelf"]
    HighShelf,
    #[name = "High Cut"]
    HighCut,
    #[name = "Notch"]
    Notch,
    #[name = "Band Pass"]
    BandPass,
    #[name = "Tilt Shelf"]
    TiltShelf,
}

impl FilterType {
    pub const ALL: [FilterType; 8] = [
        FilterType::Bell,
        FilterType::LowShelf,
        FilterType::LowCut,
        FilterType::HighShelf,
        FilterType::HighCut,
        FilterType::Notch,
        FilterType::BandPass,
        FilterType::TiltShelf,
    ];

    pub fn name(self) -> &'static str {
        match self {
            FilterType::Bell => "Bell",
            FilterType::LowShelf => "Low Shelf",
            FilterType::LowCut => "Low Cut",
            FilterType::HighShelf => "High Shelf",
            FilterType::HighCut => "High Cut",
            FilterType::Notch => "Notch",
            FilterType::BandPass => "Band Pass",
            FilterType::TiltShelf => "Tilt Shelf",
        }
    }

    pub fn has_gain(self) -> bool {
        matches!(self, FilterType::Bell | FilterType::LowShelf | FilterType::HighShelf | FilterType::TiltShelf)
    }

    pub fn has_slope(self) -> bool {
        matches!(self, FilterType::LowCut | FilterType::HighCut)
    }

    pub fn has_q(self) -> bool {
        !matches!(self, FilterType::TiltShelf)
    }
}

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slope {
    #[name = "6 dB/oct"]
    Db6,
    #[name = "12 dB/oct"]
    Db12,
    #[name = "18 dB/oct"]
    Db18,
    #[name = "24 dB/oct"]
    Db24,
    #[name = "36 dB/oct"]
    Db36,
    #[name = "48 dB/oct"]
    Db48,
    #[name = "72 dB/oct"]
    Db72,
    #[name = "96 dB/oct"]
    Db96,
}

impl Slope {
    pub const ALL: [Slope; 8] =
        [Slope::Db6, Slope::Db12, Slope::Db18, Slope::Db24, Slope::Db36, Slope::Db48, Slope::Db72, Slope::Db96];

    pub fn order(self) -> usize {
        match self {
            Slope::Db6 => 1,
            Slope::Db12 => 2,
            Slope::Db18 => 3,
            Slope::Db24 => 4,
            Slope::Db36 => 6,
            Slope::Db48 => 8,
            Slope::Db72 => 12,
            Slope::Db96 => 16,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Slope::Db6 => "6 dB/oct",
            Slope::Db12 => "12 dB/oct",
            Slope::Db18 => "18 dB/oct",
            Slope::Db24 => "24 dB/oct",
            Slope::Db36 => "36 dB/oct",
            Slope::Db48 => "48 dB/oct",
            Slope::Db72 => "72 dB/oct",
            Slope::Db96 => "96 dB/oct",
        }
    }
}

/// Which part of a stereo signal a band processes.
#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Placement {
    #[default]
    #[name = "Stereo"]
    Stereo,
    #[name = "Left"]
    Left,
    #[name = "Right"]
    Right,
    #[name = "Mid"]
    Mid,
    #[name = "Side"]
    Side,
}

impl Placement {
    pub const ALL: [Placement; 5] =
        [Placement::Stereo, Placement::Left, Placement::Right, Placement::Mid, Placement::Side];

    pub fn name(self) -> &'static str {
        match self {
            Placement::Stereo => "Stereo",
            Placement::Left => "Left",
            Placement::Right => "Right",
            Placement::Mid => "Mid",
            Placement::Side => "Side",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Placement::Stereo => "",
            Placement::Left => "L",
            Placement::Right => "R",
            Placement::Mid => "M",
            Placement::Side => "S",
        }
    }
}

// ---------------------------------------------------------------------------
// Digital biquads
// ---------------------------------------------------------------------------

/// Biquad coefficients, normalised so a0 = 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Coefs {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

impl Coefs {
    pub const IDENTITY: Coefs = Coefs { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0 };

    /// Squared magnitude at the digital frequency described by `t`.
    #[inline]
    pub fn mag2(&self, t: &Trig) -> f64 {
        let nr = self.b0 + self.b1 * t.c1 + self.b2 * t.c2;
        let ni = -(self.b1 * t.s1 + self.b2 * t.s2);
        let dr = 1.0 + self.a1 * t.c1 + self.a2 * t.c2;
        let di = -(self.a1 * t.s1 + self.a2 * t.s2);
        (nr * nr + ni * ni) / (dr * dr + di * di).max(1e-300)
    }
}

/// Precomputed trigonometry for evaluating responses at one frequency.
#[derive(Clone, Copy, Debug)]
pub struct Trig {
    c1: f64,
    s1: f64,
    c2: f64,
    s2: f64,
}

impl Trig {
    pub fn new(freq: f64, sample_rate: f64) -> Self {
        let w = 2.0 * PI * freq / sample_rate;
        Self { c1: w.cos(), s1: w.sin(), c2: (2.0 * w).cos(), s2: (2.0 * w).sin() }
    }
}

/// Transposed direct form II state (f64 for low-frequency precision).
#[derive(Clone, Copy, Debug, Default)]
pub struct State {
    z1: f64,
    z2: f64,
}

impl State {
    #[inline]
    pub fn tick(&mut self, c: &Coefs, x: f64) -> f64 {
        let y = c.b0 * x + self.z1;
        self.z1 = c.b1 * x - c.a1 * y + self.z2;
        self.z2 = c.b2 * x - c.a2 * y;
        y
    }

    pub fn reset(&mut self) {
        *self = State::default();
    }
}

/// A band's complete filter: a cascade of biquads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cascade {
    pub sections: [Coefs; MAX_SECTIONS],
    pub len: usize,
}

impl Default for Cascade {
    fn default() -> Self {
        Self { sections: [Coefs::IDENTITY; MAX_SECTIONS], len: 0 }
    }
}

impl Cascade {
    fn push(&mut self, c: Coefs) {
        if self.len < MAX_SECTIONS {
            self.sections[self.len] = c;
            self.len += 1;
        }
    }

    pub fn sections(&self) -> &[Coefs] {
        &self.sections[..self.len]
    }

    /// Linear magnitude at the frequency described by `t`.
    #[inline]
    pub fn magnitude(&self, t: &Trig) -> f64 {
        self.sections().iter().map(|c| c.mag2(t)).product::<f64>().sqrt()
    }
}

/// Per-channel processing state for one cascade.
#[derive(Clone, Copy, Debug, Default)]
pub struct CascadeState {
    states: [State; MAX_SECTIONS],
}

impl CascadeState {
    #[inline]
    pub fn process(&mut self, cascade: &Cascade, buf: &mut [f64]) {
        for (c, s) in cascade.sections().iter().zip(self.states.iter_mut()) {
            for x in buf.iter_mut() {
                *x = s.tick(c, *x);
            }
        }
    }

    pub fn reset(&mut self) {
        self.states.iter_mut().for_each(State::reset);
    }
}

// ---------------------------------------------------------------------------
// Analog prototypes and magnitude-matched conversion
// ---------------------------------------------------------------------------

/// Analog section in normalised s (centre frequency = 1 rad/s):
/// H(s) = (n[2]s² + n[1]s + n[0]) / (d[2]s² + d[1]s + d[0]).
#[derive(Clone, Copy, Debug)]
struct Analog {
    n: [f64; 3],
    d: [f64; 3],
}

impl Analog {
    /// |H(jx)|² where x = Ω / ω0.
    fn mag2(&self, x: f64) -> f64 {
        let x2 = x * x;
        let (nr, ni) = (self.n[0] - self.n[2] * x2, self.n[1] * x);
        let (dr, di) = (self.d[0] - self.d[2] * x2, self.d[1] * x);
        (nr * nr + ni * ni) / (dr * dr + di * di).max(1e-300)
    }

    /// Convert to a digital biquad for centre frequency `f0` Hz at `fs` Hz.
    fn to_digital(self, f0: f64, fs: f64) -> Coefs {
        let w0 = 2.0 * PI * f0; // analog rad/s
        let t = 1.0 / fs;
        let nyq_x = PI * fs / w0; // Nyquist expressed in normalised frequency

        if self.d[2] == 0.0 {
            // First order: exact real pole, numerator matched at DC and Nyquist.
            let p = -w0 * self.d[0] / self.d[1];
            let a1 = -(p * t).exp();
            let h0 = self.n[0] / self.d[0];
            let hn = self.mag2(nyq_x).sqrt();
            let sum = h0 * (1.0 + a1);
            let diff = hn * (1.0 - a1);
            return Coefs { b0: 0.5 * (sum + diff), b1: 0.5 * (sum - diff), b2: 0.0, a1, a2: 0.0 };
        }

        // Second order: map the analog poles exactly.
        let (d0, d1, d2) = (self.d[0], self.d[1], self.d[2]);
        let disc = d1 * d1 - 4.0 * d2 * d0;
        let (a1, a2) = if disc < 0.0 {
            let sigma = -d1 / (2.0 * d2) * w0 * t;
            // Keep the pole angle below Nyquist to avoid aliasing the pole.
            let theta = ((-disc).sqrt() / (2.0 * d2) * w0 * t).min(0.98 * PI);
            (-2.0 * sigma.exp() * theta.cos(), (2.0 * sigma).exp())
        } else {
            let sq = disc.sqrt();
            let r1 = (-d1 + sq) / (2.0 * d2) * w0 * t;
            let r2 = (-d1 - sq) / (2.0 * d2) * w0 * t;
            (-(r1.exp() + r2.exp()), (r1 + r2).exp())
        };

        let a_0 = (1.0 + a1 + a2).powi(2);
        let a_1 = (1.0 - a1 + a2).powi(2);
        let a_2 = -4.0 * a2;

        // Match points: DC, Nyquist, and the centre frequency (kept away from Nyquist).
        let wm = (w0 * t).clamp(1.0e-6, 0.9 * PI);
        let xm = wm / (w0 * t);
        let phi1 = (wm / 2.0).sin().powi(2);
        let phi0 = 1.0 - phi1;
        let phi2 = 4.0 * phi0 * phi1;

        let b_0 = self.mag2(0.0) * a_0;
        let b_1 = self.mag2(nyq_x) * a_1;
        let b_2 = (self.mag2(xm) * (a_0 * phi0 + a_1 * phi1 + a_2 * phi2) - b_0 * phi0 - b_1 * phi1) / phi2;

        let sb0 = b_0.max(0.0).sqrt();
        let sb1 = b_1.max(0.0).sqrt();
        let w = 0.5 * (sb0 + sb1);
        let b0 = 0.5 * (w + (w * w + b_2).max(0.0).sqrt());
        let b1 = 0.5 * (sb0 - sb1);
        let b2 = if b0.abs() > 1e-300 { -b_2 / (4.0 * b0) } else { 0.0 };
        Coefs { b0, b1, b2, a1, a2 }
    }
}

/// Q values of the 2nd-order sections of an `order`-th order Butterworth
/// filter (ascending), and whether there is an extra 1st-order section.
fn butterworth(order: usize) -> ([f64; MAX_SECTIONS], usize, bool) {
    let mut qs = [0.0; MAX_SECTIONS];
    let pairs = order / 2;
    for (k, q) in qs.iter_mut().enumerate().take(pairs) {
        let theta = if order.is_multiple_of(2) {
            PI * (2 * k + 1) as f64 / (2 * order) as f64
        } else {
            PI * (k + 1) as f64 / order as f64
        };
        *q = 1.0 / (2.0 * theta.cos());
    }
    // Ascending Q: the last section is the most resonant one.
    qs[..pairs].sort_by(|a, b| a.total_cmp(b));
    (qs, pairs, order % 2 == 1)
}

/// Everything that determines a band's filter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BandDesign {
    pub filter_type: FilterType,
    pub slope: Slope,
    pub freq: f32,
    pub gain_db: f32,
    pub q: f32,
}

impl BandDesign {
    pub fn design(&self, fs: f64) -> Cascade {
        let mut out = Cascade::default();
        let f0 = (self.freq as f64).clamp(1.0, 100_000.0);
        let q = (self.q as f64).clamp(0.01, 100.0);
        let g = self.gain_db as f64;
        let a = 10f64.powf(g / 40.0);
        let sa = a.sqrt();

        let mut add = |s: Analog| out.push(s.to_digital(f0, fs));

        match self.filter_type {
            FilterType::Bell => add(Analog { n: [1.0, a / q, 1.0], d: [1.0, 1.0 / (a * q), 1.0] }),
            FilterType::LowShelf => add(Analog { n: [a * a, a * sa / q, a], d: [1.0, sa / q, a] }),
            FilterType::HighShelf => add(Analog { n: [a, a * sa / q, a * a], d: [a, sa / q, 1.0] }),
            FilterType::Notch => add(Analog { n: [1.0, 0.0, 1.0], d: [1.0, 1.0 / q, 1.0] }),
            FilterType::BandPass => add(Analog { n: [0.0, 1.0 / q, 0.0], d: [1.0, 1.0 / q, 1.0] }),
            FilterType::TiltShelf => {
                // First-order shelf pivoting around f0: -g/2 below, +g/2 above.
                // H(s) = (gh·s + gl·wp) / (s + wp), with wp chosen so the
                // geometric centre of the transition lies at f0.
                let gh = 10f64.powf(g / 40.0);
                let gl = 1.0 / gh;
                let wp = gh;
                add(Analog { n: [gl * wp, gh, 0.0], d: [wp, 1.0, 0.0] });
            }
            FilterType::LowCut | FilterType::HighCut => {
                let high_pass = self.filter_type == FilterType::LowCut;
                let order = self.slope.order();
                let (qs, pairs, first_order) = butterworth(order);
                // The user's Q scales the resonance of the sharpest section.
                let resonance = q / std::f64::consts::FRAC_1_SQRT_2;
                if first_order {
                    let n = if high_pass { [0.0, 1.0, 0.0] } else { [1.0, 0.0, 0.0] };
                    add(Analog { n, d: [1.0, 1.0, 0.0] });
                }
                for (k, &qk) in qs[..pairs].iter().enumerate() {
                    let qk = if k + 1 == pairs { qk * resonance } else { qk };
                    let n = if high_pass { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
                    add(Analog { n, d: [1.0, 1.0 / qk, 1.0] });
                }
            }
        }
        out
    }
}

/// Filter used when soloing a band: isolates the region the band affects.
pub fn design_solo(filter_type: FilterType, freq: f32, q: f32, fs: f64) -> Cascade {
    let q = q.clamp(0.3, 20.0);
    let (filter_type, slope, q) = match filter_type {
        FilterType::Bell | FilterType::Notch | FilterType::BandPass => (FilterType::BandPass, Slope::Db12, q),
        FilterType::LowShelf | FilterType::LowCut => (FilterType::HighCut, Slope::Db12, std::f32::consts::FRAC_1_SQRT_2),
        FilterType::HighShelf | FilterType::HighCut => (FilterType::LowCut, Slope::Db12, std::f32::consts::FRAC_1_SQRT_2),
        FilterType::TiltShelf => return Cascade::default(),
    };
    BandDesign { filter_type, slope, freq, gain_db: 0.0, q }.design(fs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db_at(c: &Cascade, f: f64, fs: f64) -> f64 {
        20.0 * c.magnitude(&Trig::new(f, fs)).log10()
    }

    fn band(t: FilterType, freq: f32, gain_db: f32, q: f32, slope: Slope) -> BandDesign {
        BandDesign { filter_type: t, slope, freq, gain_db, q }
    }

    fn assert_stable(c: &Cascade) {
        for s in c.sections() {
            // Jury stability criterion for a 2nd-order denominator.
            assert!(s.a2.abs() < 1.0 && s.a1.abs() < 1.0 + s.a2, "unstable: {s:?}");
        }
    }

    #[test]
    fn bell_hits_gain_at_centre() {
        for &fs in &[44_100.0, 48_000.0, 96_000.0] {
            for &f in &[30.0, 1000.0, 12_000.0, 18_000.0] {
                let c = band(FilterType::Bell, f, 9.0, 1.5, Slope::Db12).design(fs);
                assert_stable(&c);
                let db = db_at(&c, f as f64, fs);
                assert!((db - 9.0).abs() < 0.05, "fs={fs} f={f}: {db} dB");
                // Far away it's flat.
                assert!(db_at(&c, (f as f64 / 20.0).max(5.0), fs).abs() < 0.3);
            }
        }
    }

    #[test]
    fn high_bell_is_not_cramped() {
        // The analog bell is still +2.6 dB at 1.5x the centre frequency; a bilinear
        // design at 44.1 kHz would be almost back to 0 dB.
        let fs = 44_100.0;
        let c = band(FilterType::Bell, 12_000.0, 12.0, 1.0, Slope::Db12).design(fs);
        let a = 10f64.powf(12.0 / 40.0);
        let analog = Analog { n: [1.0, a, 1.0], d: [1.0, 1.0 / a, 1.0] };
        for &f in &[6_000.0, 16_000.0, 20_000.0] {
            let expected = 10.0 * analog.mag2(f / 12_000.0).log10();
            let got = db_at(&c, f, fs);
            assert!((got - expected).abs() < 1.0, "f={f}: got {got}, analog {expected}");
        }
    }

    #[test]
    fn cut_slopes() {
        let fs = 48_000.0;
        for slope in Slope::ALL {
            let c = band(FilterType::LowCut, 200.0, 0.0, std::f32::consts::FRAC_1_SQRT_2, slope).design(fs);
            assert_stable(&c);
            assert!((db_at(&c, 200.0, fs) + 3.01).abs() < 0.2, "{slope:?} at fc: {}", db_at(&c, 200.0, fs));
            // One and two octaves below: asymptotic slope.
            let drop = db_at(&c, 50.0, fs) - db_at(&c, 25.0, fs);
            let expected = 6.02 * slope.order() as f64;
            assert!((drop - expected).abs() < 1.0, "{slope:?}: {drop} vs {expected}");
            assert!(db_at(&c, 5_000.0, fs).abs() < 0.1);

            let c = band(FilterType::HighCut, 2_000.0, 0.0, std::f32::consts::FRAC_1_SQRT_2, slope).design(fs);
            assert_stable(&c);
            assert!((db_at(&c, 2_000.0, fs) + 3.01).abs() < 0.3, "{slope:?} hc: {}", db_at(&c, 2_000.0, fs));
            assert!(db_at(&c, 100.0, fs).abs() < 0.1);
        }
    }

    #[test]
    fn shelves_and_tilt() {
        let fs = 48_000.0;
        let c = band(FilterType::LowShelf, 200.0, 6.0, std::f32::consts::FRAC_1_SQRT_2, Slope::Db12).design(fs);
        assert!((db_at(&c, 10.0, fs) - 6.0).abs() < 0.1);
        assert!((db_at(&c, 200.0, fs) - 3.0).abs() < 0.1);
        assert!(db_at(&c, 10_000.0, fs).abs() < 0.1);

        let c = band(FilterType::HighShelf, 5_000.0, -8.0, std::f32::consts::FRAC_1_SQRT_2, Slope::Db12).design(fs);
        assert!((db_at(&c, 20_000.0, fs) + 8.0).abs() < 0.5);
        assert!(db_at(&c, 100.0, fs).abs() < 0.1);

        let c = band(FilterType::TiltShelf, 1_000.0, 6.0, 1.0, Slope::Db12).design(fs);
        assert!((db_at(&c, 10.0, fs) + 3.0).abs() < 0.1);
        assert!((db_at(&c, 1_000.0, fs)).abs() < 0.1);
        assert!((db_at(&c, 23_000.0, fs) - 3.0).abs() < 0.3);
    }

    #[test]
    fn notch_and_band_pass() {
        let fs = 48_000.0;
        let c = band(FilterType::Notch, 1_000.0, 0.0, 4.0, Slope::Db12).design(fs);
        assert_stable(&c);
        assert!(db_at(&c, 1_000.0, fs) < -60.0);
        assert!(db_at(&c, 100.0, fs).abs() < 0.1);

        let c = band(FilterType::BandPass, 1_000.0, 0.0, 2.0, Slope::Db12).design(fs);
        assert!(db_at(&c, 1_000.0, fs).abs() < 0.05);
        assert!(db_at(&c, 100.0, fs) < -20.0);
    }

    #[test]
    fn processing_matches_response() {
        // Run a sine through the filter and compare to the computed magnitude.
        let fs = 48_000.0;
        let c = band(FilterType::Bell, 3_000.0, -7.0, 2.0, Slope::Db12).design(fs);
        let mut st = CascadeState::default();
        let f = 3_000.0;
        let mut buf: Vec<f64> = (0..48_000).map(|i| (2.0 * PI * f * i as f64 / fs).sin()).collect();
        st.process(&c, &mut buf);
        let peak = buf[24_000..].iter().fold(0.0f64, |m, v| m.max(v.abs()));
        assert!((20.0 * peak.log10() + 7.0).abs() < 0.1, "peak {}", 20.0 * peak.log10());
    }
}
