//! The presets that come with the piano. They are files like the user's own, so new ones
//! can be made in the window. What they leave out has its default value.

pub const FACTORY: &[(&str, &str)] = &[
    ("Dyno", include_str!("../presets/Dyno.json")),
    ("Felt Tips 1970", include_str!("../presets/Felt Tips 1970.json")),
    ("Hard Bark", include_str!("../presets/Hard Bark.json")),
    ("Overtone Voicing", include_str!("../presets/Overtone Voicing.json")),
    ("Stage 73", include_str!("../presets/Stage 73.json")),
    ("Suitcase 73", include_str!("../presets/Suitcase 73.json")),
];

#[cfg(test)]
mod tests {
    #[test]
    fn presets_have_known_parameters_and_values_in_range() {
        pedal::testing::assert_presets_fit(&crate::EPianoParams::default(), super::FACTORY);
    }
}
