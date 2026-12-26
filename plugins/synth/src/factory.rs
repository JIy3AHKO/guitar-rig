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
    #[test]
    fn presets_have_known_parameters_and_values_in_range() {
        pedal::testing::assert_presets_fit(&crate::params::SynthParams::default(), super::FACTORY);
    }
}
