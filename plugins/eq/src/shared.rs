//! State shared between the audio thread and the window.

use pedal::analyzer::Ring;
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};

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
    pub solo_band: AtomicI32,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            pre: Ring::default(),
            post: Ring::default(),
            sample_rate: AtomicU32::new(48_000f32.to_bits()),
            meter_l: Meter::default(),
            meter_r: Meter::default(),
            solo_band: AtomicI32::new(-1),
        }
    }
}

impl Shared {
    pub fn sample_rate(&self) -> f32 {
        f32::from_bits(self.sample_rate.load(Ordering::Relaxed))
    }
}
