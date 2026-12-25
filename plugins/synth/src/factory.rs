//! The presets that come with the synthesizer. They are files like the user's own, so
//! new ones can be made in the window. What they leave out has its default value.

macro_rules! presets {
    ($($name:literal),* $(,)?) => {
        &[$(($name, include_str!(concat!("../presets/", $name, ".json")))),*]
    };
}

pub const FACTORY: &[(&str, &str)] = presets![
    "80s Brass",
    "80s December",
    "80s Snow Bells",
    "Bass Acid",
    "Bass Reese",
    "Bass Round",
    "Bass Rubber",
    "Bass Sub",
    "Bass Wobble",
    "Lead Lowrider",
    "Lead Westside",
    "Lead Worm",
    "Pad Choir",
    "Pad Dust",
    "Pad Glass",
    "Pad Warm",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::SynthParams;
    use nih_plug::prelude::*;
    use serde_json::{Map, Value};
    use std::collections::HashMap;

    #[test]
    fn presets_have_known_parameters_and_values_in_range() {
        let params = SynthParams::default();
        let by_id: HashMap<_, _> = params.param_map().into_iter().map(|(id, param, _)| (id, param)).collect();
        for (name, preset) in FACTORY {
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
}
