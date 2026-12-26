//! Helpers for the plugins' tests.

use nih_plug::prelude::*;
use serde_json::{Map, Value};
use std::collections::HashMap;

use crate::Effect;

pub const SR: f32 = 48_000.0;

/// Default parameters with settled smoothers, as the host wrapper would provide.
/// Override what the DSP reads with `param.smoothed.reset(value)`.
pub fn params<E: Effect>() -> E::Params {
    let params = E::Params::default();
    for (_, param, _) in params.param_map() {
        if let ParamPtr::FloatParam(p) = param {
            // SAFETY: `params` outlives the pointer.
            let p = unsafe { &*p };
            p.smoothed.reset(p.value());
        }
    }
    params
}

pub fn run<E: Effect>(params: &E::Params, input: &[f32]) -> Vec<f32> {
    let mut effect = E::new(params);
    effect.prepare(SR);
    let mut out = input.to_vec();
    for chunk in out.chunks_mut(64) {
        effect.process(params, chunk);
    }
    out
}

/// Checks that a loud, noisy, guitar-ish signal gives a finite, non-silent
/// output below `max`.
pub fn assert_bounded<E: Effect>(params: &E::Params, max: f32) {
    let mut seed = 12345u32;
    let input: Vec<f32> = (0..SR as usize * 3)
        .map(|i| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (seed >> 9) as f32 / (1u32 << 23) as f32 - 0.5;
            let t = i as f32 / SR;
            0.8 * (2.0 * std::f32::consts::PI * 110.0 * t).sin() + 0.2 * noise
        })
        .collect();
    let out = run::<E>(params, &input);
    let peak = out.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    assert!(out.iter().all(|v| v.is_finite()), "non-finite output");
    assert!(peak < max, "peak {peak} exceeds {max}");
    assert!(peak > 1.0e-4, "output is silent");
}

/// Checks that factory presets have known parameters and values in range.
pub fn assert_presets_fit(params: &dyn Params, factory: &[(&str, &str)]) {
    let by_id: HashMap<_, _> = params.param_map().into_iter().map(|(id, param, _)| (id, param)).collect();
    for (name, preset) in factory {
        for (id, value) in serde_json::from_str::<Map<String, Value>>(preset).unwrap() {
            let param = by_id.get(&id).unwrap_or_else(|| panic!("{name}: no {id}"));
            // SAFETY: `params` outlives the pointer.
            let valid = unsafe {
                match param {
                    ParamPtr::EnumParam(_) => param.string_to_normalized_value(value.as_str().unwrap()).is_some(),
                    ParamPtr::BoolParam(_) => value.is_boolean(),
                    _ => {
                        let plain = value.as_f64().unwrap() as f32;
                        let kept = param.preview_plain(param.preview_normalized(plain));
                        (kept - plain).abs() <= 1e-3 * plain.abs().max(1.0)
                    }
                }
            };
            assert!(valid, "{name}: {id} can't be {value}");
        }
    }
}
