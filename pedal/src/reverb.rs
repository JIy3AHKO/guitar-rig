//! The core of a Freeverb-style reverb: 8 damped combs + 4 allpasses.

use crate::filters::undenormal;

// Classic Freeverb tunings at 44.1 kHz.
const COMB_TUNINGS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const ALLPASS_TUNINGS: [usize; 4] = [556, 441, 341, 225];
const INPUT_GAIN: f32 = 0.015;
const WET_SCALE: f32 = 3.0;

struct Comb {
    buf: Vec<f32>,
    idx: usize,
    store: f32,
}

impl Comb {
    fn new(len: usize) -> Self {
        Self { buf: vec![0.0; len.max(1)], idx: 0, store: 0.0 }
    }

    #[inline]
    fn process(&mut self, x: f32, feedback: f32, damp: f32) -> f32 {
        let out = self.buf[self.idx];
        self.store = undenormal(out * (1.0 - damp) + self.store * damp);
        self.buf[self.idx] = x + self.store * feedback;
        self.idx += 1;
        if self.idx == self.buf.len() {
            self.idx = 0;
        }
        out
    }

    fn reset(&mut self) {
        self.buf.iter_mut().for_each(|s| *s = 0.0);
        self.store = 0.0;
        self.idx = 0;
    }
}

struct Allpass {
    buf: Vec<f32>,
    idx: usize,
}

impl Allpass {
    fn new(len: usize) -> Self {
        Self { buf: vec![0.0; len.max(1)], idx: 0 }
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let bufout = self.buf[self.idx];
        self.buf[self.idx] = undenormal(x + bufout * 0.5);
        self.idx += 1;
        if self.idx == self.buf.len() {
            self.idx = 0;
        }
        bufout - x
    }

    fn reset(&mut self) {
        self.buf.iter_mut().for_each(|s| *s = 0.0);
        self.idx = 0;
    }
}

/// One channel. For stereo, give the second one a `spread` of a few samples.
#[derive(Default)]
pub struct Tank {
    combs: Vec<Comb>,
    allpasses: Vec<Allpass>,
}

impl Tank {
    pub fn new(sr: f32, spread: usize) -> Self {
        let len = |t: usize| ((t + spread) as f32 * sr / 44_100.0) as usize;
        Self {
            combs: COMB_TUNINGS.iter().map(|&t| Comb::new(len(t))).collect(),
            allpasses: ALLPASS_TUNINGS.iter().map(|&t| Allpass::new(len(t))).collect(),
        }
    }

    /// The wet signal. `size` and `damping` go from 0 to 1.
    #[inline]
    pub fn process(&mut self, x: f32, size: f32, damping: f32) -> f32 {
        let (feedback, damp) = (0.7 + size * 0.28, damping * 0.4);
        let mut wet = 0.0;
        for comb in &mut self.combs {
            wet += comb.process(x * INPUT_GAIN, feedback, damp);
        }
        for allpass in &mut self.allpasses {
            wet = allpass.process(wet);
        }
        wet * WET_SCALE
    }

    pub fn reset(&mut self) {
        self.combs.iter_mut().for_each(Comb::reset);
        self.allpasses.iter_mut().for_each(Allpass::reset);
    }
}
