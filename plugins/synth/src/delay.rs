//! A delay line, for everything that needs one.

pub struct DelayLine {
    buf: Vec<f32>,
    write: usize,
}

impl DelayLine {
    pub fn new(max: usize) -> Self {
        Self { buf: vec![0.0; max + 2], write: 0 }
    }

    pub fn reset(&mut self) {
        self.buf.fill(0.0);
    }

    pub fn push(&mut self, x: f32) {
        self.buf[self.write] = x;
        self.write = (self.write + 1) % self.buf.len();
    }

    /// What was pushed `samples` ago (1 is the last one), interpolated.
    #[inline]
    pub fn read(&self, samples: f32) -> f32 {
        let len = self.buf.len();
        let samples = samples.clamp(1.0, (len - 1) as f32);
        let whole = samples as usize;
        let at = |ago: usize| self.buf[(self.write + len - ago) % len];
        at(whole) + (at(whole + 1) - at(whole)) * (samples - whole as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_between_samples() {
        let mut line = DelayLine::new(10);
        (0..100).for_each(|i| line.push(i as f32));
        assert_eq!([1.0, 2.5, 10.0].map(|t| line.read(t)), [99.0, 97.5, 90.0]);
    }
}
