//! Turns notes into sound: gives them voices and mixes those.

use nih_plug::prelude::*;
use pedal::filters::OnePoleLp;

use crate::fx::{Eq, Fx};
use crate::modulation::{Source, Sources, SOURCES};
use crate::params::{dest, SynthParams, VoiceMode, LFOS, MACROS, SLOTS};
use crate::voice::{Key, Voice};
use crate::{Frame, BLOCK};

const POLYPHONY: usize = 16;
/// More than can sound, so that a stolen voice can fade out.
const VOICES: usize = 2 * POLYPHONY;
/// How long a parameter takes to follow the knob, so that it doesn't click.
const SMOOTHING_SECONDS: f32 = 0.01;
/// More keys than hands can hold.
const MAX_KEYS: usize = 128;

/// Where the host is.
#[derive(Clone, Copy)]
pub struct Position {
    pub tempo: f64,
    /// In quarter notes, while it plays.
    pub beats: Option<f64>,
}

#[derive(Clone, Copy, Default)]
struct Slot {
    source: usize,
    via: usize,
    dest: usize,
    amount: f32,
}

/// What the voices need to know in a block.
pub struct Context<'a> {
    pub p: &'a SynthParams,
    pub sr: f32,
    pub tempo: f64,
    pub bend: f32,
    pub pedal: bool,
    /// The parameters without modulation.
    pub plain: [f32; dest::COUNT],
    normalized: [f32; dest::COUNT],
    dests: [&'a FloatParam; dest::COUNT],
    slots: [Slot; SLOTS],
    used: usize,
}

impl Context<'_> {
    /// The values of the parameters with modulation.
    pub fn modulate(&self, sources: &Sources) -> [f32; dest::COUNT] {
        let slots = &self.slots[..self.used];
        let mut normalized = self.normalized;
        for slot in slots {
            normalized[slot.dest] += slot.amount * sources[slot.source] * sources[slot.via];
        }
        let mut values = self.plain;
        for slot in slots {
            values[slot.dest] = self.dests[slot.dest].preview_plain(normalized[slot.dest].clamp(0.0, 1.0));
        }
        values
    }
}

pub struct Engine {
    sr: f32,
    voices: Vec<Voice>,
    /// Those that are down, for the mono modes.
    keys: Vec<Key>,
    notes_played: u64,
    last_note: Option<f32>,
    bend: f32,
    pedal: bool,
    pressure: f32,
    /// Of the newest voice: they modulate the effects.
    sources: Sources,
    lfo_pos: [f64; LFOS],
    /// Smoothed values of the parameters and of the modulation amounts.
    normalized: Option<[f32; dest::COUNT]>,
    amounts: [f32; SLOTS],
    fx: [Fx; 2],
    eq: Eq,
    dc: [OnePoleLp; 2],
    /// With modulation, for the window.
    pub values: [f32; dest::COUNT],
}

impl Engine {
    pub fn new(sr: f32) -> Self {
        let mut dc = [OnePoleLp::default(); 2];
        dc.iter_mut().for_each(|lp| lp.set_cutoff(sr, 5.0));
        let mut sources = [0.0; SOURCES];
        sources[Source::Off as usize] = 1.0;
        Self {
            sr,
            voices: (0..VOICES).map(|_| Voice::new(sr)).collect(),
            keys: Vec::with_capacity(MAX_KEYS),
            notes_played: 0,
            last_note: None,
            bend: 0.0,
            pedal: false,
            pressure: 0.0,
            sources,
            lfo_pos: [0.0; LFOS],
            normalized: None,
            amounts: [0.0; SLOTS],
            fx: std::array::from_fn(|_| Fx::new(sr)),
            eq: Eq::new(sr),
            dc,
            values: [0.0; dest::COUNT],
        }
    }

    pub fn reset(&mut self) {
        self.voices.iter_mut().for_each(|v| v.on = false);
        self.keys.clear();
        self.last_note = None;
        self.bend = 0.0;
        self.pedal = false;
        self.pressure = 0.0;
        self.sources[Source::Env1 as usize..].fill(0.0);
        self.lfo_pos = [0.0; LFOS];
        self.normalized = None;
        self.fx.iter_mut().for_each(Fx::reset);
        self.eq.reset();
        self.dc.iter_mut().for_each(OnePoleLp::reset);
    }

    /// Whether any voice is sounding.
    pub fn active(&self) -> bool {
        self.voices.iter().any(|v| v.on)
    }

    fn newest(&self) -> Option<&Voice> {
        self.voices.iter().filter(|v| v.sounding()).max_by_key(|v| v.age)
    }

    /// Where the LFOs are that the newest voice hears, in cycles.
    pub fn lfo_positions(&self) -> [f64; LFOS] {
        self.newest().map_or(self.lfo_pos, |v| v.lfo_pos)
    }

    pub fn event(&mut self, p: &SynthParams, event: NoteEvent<()>) {
        match event {
            NoteEvent::NoteOn { channel, note, velocity, .. } => self.note_on(p, Key { channel, note, velocity }),
            NoteEvent::NoteOff { channel, note, .. } => self.note_off(p, channel, note),
            NoteEvent::Choke { channel, note, .. } => {
                self.keys.retain(|k| !k.is(channel, note));
                self.voices_of(channel, note).for_each(|v| v.cut = true);
            }
            NoteEvent::PolyPressure { channel, note, pressure, .. } => {
                self.voices_of(channel, note).for_each(|v| v.pressure = pressure);
            }
            NoteEvent::MidiChannelPressure { pressure, .. } => {
                self.pressure = pressure;
                self.voices.iter_mut().for_each(|v| v.pressure = pressure);
            }
            NoteEvent::MidiPitchBend { value, .. } => self.bend = value * 2.0 - 1.0,
            NoteEvent::MidiCC { cc, value, .. } => match cc {
                control_change::MODULATION_MSB => self.sources[Source::Wheel as usize] = value,
                control_change::DAMPER_PEDAL => self.pedal = value >= 0.5,
                control_change::ALL_SOUND_OFF | control_change::ALL_NOTES_OFF => {
                    self.keys.clear();
                    self.voices.iter_mut().for_each(|v| v.cut = true);
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn voices_of(&mut self, channel: u8, note: u8) -> impl Iterator<Item = &mut Voice> {
        self.voices.iter_mut().filter(move |v| v.sounding() && v.key.is(channel, note))
    }

    fn note_on(&mut self, p: &SynthParams, key: Key) {
        self.keys.retain(|k| !k.is(key.channel, key.note));
        if self.keys.len() == MAX_KEYS {
            self.keys.remove(0);
        }
        self.keys.push(key);

        let mode = p.voice.mode.value();
        let glide = p.voice.glide.value();
        let note = key.note as f32;
        if mode != VoiceMode::Poly {
            if let Some(voice) = self.voices.iter_mut().filter(|v| v.sounding()).max_by_key(|v| v.age) {
                let overlaps = voice.held;
                voice.move_to(key, glide);
                if mode == VoiceMode::Mono || !overlaps {
                    voice.trigger();
                }
                self.last_note = Some(note);
                return;
            }
        }

        if self.voices.iter().filter(|v| v.sounding()).count() == POLYPHONY {
            // Steal the oldest voice, preferably of a released key.
            let oldest = self.voices.iter_mut().filter(|v| v.sounding()).min_by_key(|v| (v.held, v.age));
            oldest.unwrap().cut = true;
        }
        let free = self.voices.iter_mut().filter(|v| !v.sounding()).min_by(|a, b| a.level().total_cmp(&b.level()));
        let from = self.last_note.replace(note).unwrap_or(note);
        free.unwrap().start(key, from, self.notes_played, self.pressure, p.voice.restart.value());
        self.notes_played += 1;
    }

    fn note_off(&mut self, p: &SynthParams, channel: u8, note: u8) {
        self.keys.retain(|k| !k.is(channel, note));
        // In the mono modes it goes back to a key that is still down.
        let back_to = self.keys.last().copied().filter(|_| p.voice.mode.value() != VoiceMode::Poly);
        let glide = p.voice.glide.value();
        for voice in self.voices_of(channel, note) {
            match back_to {
                Some(key) => voice.move_to(key, glide),
                None => voice.held = false,
            }
        }
    }

    /// Fills a block of any length.
    pub fn render(&mut self, p: &SynthParams, mut at: Position, left: &mut [f32], right: &mut [f32]) {
        for (left, right) in left.chunks_mut(BLOCK).zip(right.chunks_mut(BLOCK)) {
            self.block(p, at, left, right);
            at.beats = at.beats.map(|b| b + left.len() as f64 / self.sr as f64 * at.tempo / 60.0);
        }
    }

    /// Lets the parameters move towards where the knobs are.
    fn context<'a>(&mut self, p: &'a SynthParams, tempo: f64, samples: usize) -> Context<'a> {
        let dests = p.dests();
        let targets = dests.map(|d| d.modulated_normalized_value());
        let first = self.normalized.is_none();
        let follow = if first { 1.0 } else { 1.0 - (-(samples as f32) / (SMOOTHING_SECONDS * self.sr)).exp() };
        let approach = |value: &mut f32, target: f32| {
            *value += (target - *value) * follow;
            // So that what is off is exactly 0.
            if (target - *value).abs() < 1e-5 {
                *value = target;
            }
        };
        let normalized = self.normalized.get_or_insert(targets);
        normalized.iter_mut().zip(targets).for_each(|(value, target)| approach(value, target));

        let (mut slots, mut used) = ([Slot::default(); SLOTS], 0);
        for (slot, amount) in p.slots.iter().zip(&mut self.amounts) {
            approach(amount, slot.amount.value());
            if slot.used() {
                slots[used] = Slot {
                    source: slot.source.value() as usize,
                    via: slot.via.value() as usize,
                    dest: slot.dest.value() as usize - 1,
                    amount: *amount,
                };
                used += 1;
            }
        }
        Context {
            p,
            sr: self.sr,
            tempo,
            bend: self.bend * p.voice.bend.value() as f32,
            pedal: self.pedal,
            plain: std::array::from_fn(|i| dests[i].preview_plain(normalized[i])),
            normalized: *normalized,
            dests,
            slots,
            used,
        }
    }

    fn block(&mut self, p: &SynthParams, at: Position, left: &mut [f32], right: &mut [f32]) {
        let n = left.len();
        let cx = self.context(p, at.tempo, n);
        for i in 0..MACROS {
            self.sources[Source::Macro1 as usize + i] = p.macros[i].value.value();
        }
        for (i, lfo) in p.lfo.iter().enumerate() {
            let [rate, morph] = dest::group(&self.values, dest::LFO + 2 * i);
            let speed = lfo.speed(rate, at.tempo);
            self.lfo_pos[i] = match at.beats {
                Some(beats) if lfo.sync.value() => beats * 60.0 / at.tempo * speed,
                _ => self.lfo_pos[i] + speed * n as f64 / self.sr as f64,
            };
            if !lfo.restart.value() {
                self.sources[Source::Lfo1 as usize + i] = lfo.at(self.lfo_pos[i], morph);
            }
        }

        let mut mix = [[0.0f32; 2]; BLOCK];
        let mix = &mut mix[..n];
        let shared = self.sources;
        for voice in self.voices.iter_mut().filter(|v| v.on) {
            voice.render(&cx, &shared, &self.lfo_pos, mix);
        }
        if let Some(sources) = self.newest().map(|v| v.sources) {
            self.sources = sources;
        }

        self.values = cx.modulate(&self.sources);
        for (i, fx) in self.fx.iter_mut().enumerate() {
            fx.process(p.fx[i].kind.value(), dest::group(&self.values, dest::FX + 4 * i), at.tempo, mix);
        }
        self.eq.process(dest::group(&self.values, dest::EQ), mix);
        for ((l, r), frame) in left.iter_mut().zip(right).zip(mix) {
            let gain = p.volume.smoothed.next();
            let [x, y]: Frame = std::array::from_fn(|ch| (frame[ch] - self.dc[ch].process(frame[ch])) * gain);
            (*l, *r) = (x, y);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::FilterKind;
    use crate::fx::FxKind;
    use crate::insert::InsertKind;
    use crate::params::{ModOscMode, ModOscTarget, OscMode};
    use crate::wavetable::Table;

    const SR: f32 = 48_000.0;
    const A4: u8 = 69;

    fn set(param: &mut FloatParam, value: f32) {
        let (min, max) = (param.preview_plain(0.0), param.preview_plain(1.0));
        *param = FloatParam::new("", value, FloatRange::Linear { min, max });
    }

    fn choose<T: Enum + PartialEq + 'static>(param: &mut EnumParam<T>, value: T) {
        *param = EnumParam::new("", value);
    }

    /// Route a source to a parameter, in the second slot.
    fn connect(p: &mut SynthParams, source: Source, dest: usize, amount: f32) {
        choose(&mut p.slots[1].source, source);
        p.slots[1].dest = IntParam::new("", dest as i32 + 1, IntRange::Linear { min: 0, max: dest::COUNT as i32 });
        set(&mut p.slots[1].amount, amount);
    }

    /// A plain sine without a filter.
    fn setup() -> (Engine, SynthParams) {
        let mut p = SynthParams::default();
        set(&mut p.osc[0].position, 0.0);
        choose(&mut p.filter[0].kind, FilterKind::Off);
        p.volume.smoothed.reset(1.0);
        (Engine::new(SR), p)
    }

    fn on(note: u8) -> NoteEvent<()> {
        NoteEvent::NoteOn { timing: 0, voice_id: None, channel: 0, note, velocity: 1.0 }
    }

    fn off(note: u8) -> NoteEvent<()> {
        NoteEvent::NoteOff { timing: 0, voice_id: None, channel: 0, note, velocity: 0.0 }
    }

    fn cc(cc: u8, value: f32) -> NoteEvent<()> {
        NoteEvent::MidiCC { timing: 0, channel: 0, cc, value }
    }

    /// Both channels, in host blocks of an odd size.
    fn render_stereo(engine: &mut Engine, p: &SynthParams, seconds: f32) -> (Vec<f32>, Vec<f32>) {
        let mut left = vec![0.0; (seconds * SR) as usize];
        let mut right = left.clone();
        for (l, r) in left.chunks_mut(100).zip(right.chunks_mut(100)) {
            engine.render(p, Position { tempo: 120.0, beats: None }, l, r);
        }
        assert!(left.iter().chain(&right).all(|x| x.is_finite()));
        (left, right)
    }

    fn render(engine: &mut Engine, p: &SynthParams, seconds: f32) -> Vec<f32> {
        render_stereo(engine, p, seconds).0
    }

    fn peak(x: &[f32]) -> f32 {
        x.iter().fold(0.0, |m, x| m.max(x.abs()))
    }

    fn largest_step(x: &[f32]) -> f32 {
        x.windows(2).fold(0.0, |m, w| m.max((w[1] - w[0]).abs()))
    }

    fn frequency(x: &[f32]) -> f32 {
        let rising = x.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        rising as f32 * SR / x.len() as f32
    }

    /// The amplitude of one frequency.
    fn amplitude(x: &[f32], hz: f32) -> f32 {
        let tau = std::f64::consts::TAU;
        let (mut re, mut im) = (0.0, 0.0);
        for (i, sample) in x.iter().enumerate() {
            let window = 1.0 - (tau * i as f64 / x.len() as f64).cos();
            let (sin, cos) = (tau * hz as f64 * i as f64 / SR as f64).sin_cos();
            re += *sample as f64 * cos * window;
            im += *sample as f64 * sin * window;
        }
        (re.hypot(im) * 2.0 / x.len() as f64) as f32
    }

    #[test]
    fn keys_bend_and_pitch_set_the_frequency() {
        for (note, bend, pitch, hz) in [(A4, 0.5, 0.0, 440.0), (A4 - 12, 0.5, 0.0, 220.0), (A4, 1.0, 0.0, 493.9), (A4, 0.5, 7.0, 659.3)] {
            let (mut engine, mut p) = setup();
            set(&mut p.osc[0].pitch, pitch);
            engine.event(&p, on(note));
            engine.event(&p, NoteEvent::MidiPitchBend { timing: 0, channel: 0, value: bend });
            let heard = frequency(&render(&mut engine, &p, 1.0));
            assert!((heard - hz).abs() < 2.0, "{heard} Hz instead of {hz}");
        }
    }

    #[test]
    fn does_not_alias() {
        // The warped modes have corners, which very high notes can't be spared.
        for (mode, note, hz, limit) in [
            (OscMode::Spectrum, 105, 3520.0, -100.0),
            (OscMode::Formant, A4, 440.0, -40.0),
            (OscMode::Bend, A4, 440.0, -40.0),
        ] {
            let (mut engine, mut p) = setup();
            choose(&mut p.osc[0].mode, mode);
            // A saw.
            set(&mut p.osc[0].position, 0.667);
            set(&mut p.osc[0].intensity, if mode == OscMode::Spectrum { 1.0 } else { 0.4 });
            engine.event(&p, on(note));
            let out = &render(&mut engine, &p, 2.0)[48_000..];
            // Harmonics above Nyquist would be mirrored to these. The highest can't be heard.
            for harmonic in (1..).skip_while(|h| SR - hz * *h as f32 > 16_000.0).take_while(|h| hz * (*h as f32) < SR) {
                let alias = SR - hz * harmonic as f32;
                let db = 20.0 * (amplitude(out, alias) / amplitude(out, hz)).log10();
                assert!(db < limit, "{mode:?}: {db} dB at {alias} Hz");
            }
        }
    }

    #[test]
    fn notes_end_and_the_pedal_holds_them() {
        let (mut engine, p) = setup();
        engine.event(&p, cc(control_change::DAMPER_PEDAL, 1.0));
        engine.event(&p, on(A4));
        engine.event(&p, off(A4));
        assert!(peak(&render(&mut engine, &p, 1.0)[40_000..]) > 0.1);
        engine.event(&p, cc(control_change::DAMPER_PEDAL, 0.0));
        render(&mut engine, &p, 0.5);
        assert!(!engine.active());
        assert!(peak(&render(&mut engine, &p, 1.0)[40_000..]) < 1e-6);
    }

    #[test]
    fn no_clicks() {
        // Notes start, overlap, get stolen and end, and a knob is turned.
        let (mut engine, mut p) = setup();
        set(&mut p.amp_velocity, 0.0);
        set(&mut p.env[3].attack, 5.0);
        choose(&mut p.voice.mode, VoiceMode::Poly);
        p.voice.restart = BoolParam::new("", true);
        let mut out = Vec::new();
        for i in 0..40 {
            engine.event(&p, on(40 + i % 20));
            out.extend(render(&mut engine, &p, 0.02));
            if i % 3 == 0 {
                engine.event(&p, off(40 + i % 20));
            }
            set(&mut p.osc[0].amp, if i % 2 == 0 { 0.1 } else { 0.8 });
        }
        // Up to 16 sines of up to 175 Hz.
        let steepest = 16.0 * 0.3 * 0.8 * std::f32::consts::TAU * 175.0 / SR;
        assert!(largest_step(&out) < steepest * 0.5, "{} of {steepest}", largest_step(&out));
    }

    #[test]
    fn unison_is_wide_and_mono_without_it() {
        let (mut engine, mut p) = setup();
        engine.event(&p, on(A4));
        let (left, right) = render_stereo(&mut engine, &p, 0.5);
        assert!(left.iter().zip(&right).all(|(l, r)| (l - r).abs() < 1e-6));

        p.voice.unison = IntParam::new("", 7, IntRange::Linear { min: 1, max: 8 });
        engine.reset();
        engine.event(&p, on(A4));
        let (left, right) = render_stereo(&mut engine, &p, 0.5);
        assert!(left.iter().zip(&right).any(|(l, r)| (l - r).abs() > 0.05));
    }

    #[test]
    fn mono_modes_go_back_to_held_keys() {
        for mode in [VoiceMode::Mono, VoiceMode::Legato] {
            let (mut engine, mut p) = setup();
            choose(&mut p.voice.mode, mode);
            let mut heard = Vec::new();
            for event in [on(A4), on(A4 + 12), off(A4 + 12)] {
                engine.event(&p, event);
                assert!(engine.voices.iter().filter(|v| v.sounding()).count() == 1);
                heard.push(frequency(&render(&mut engine, &p, 1.0)).round());
            }
            assert!((heard[0] - 440.0).abs() < 2.0 && (heard[1] - 880.0).abs() < 2.0 && heard[2] == heard[0], "{heard:?}");
            engine.event(&p, off(A4));
            render(&mut engine, &p, 0.5);
            assert!(!engine.active());
        }
    }

    #[test]
    fn only_mono_restarts_the_envelopes() {
        for (mode, restarts) in [(VoiceMode::Mono, true), (VoiceMode::Legato, false)] {
            let (mut engine, mut p) = setup();
            choose(&mut p.voice.mode, mode);
            set(&mut p.env[3].sustain, 0.1);
            engine.event(&p, on(A4));
            render(&mut engine, &p, 1.0);
            engine.event(&p, on(A4 + 2));
            assert_eq!(peak(&render(&mut engine, &p, 0.05)) > 0.15, restarts);
        }
    }

    #[test]
    fn glides_to_the_next_note() {
        let (mut engine, mut p) = setup();
        choose(&mut p.voice.mode, VoiceMode::Legato);
        set(&mut p.voice.glide, 1000.0);
        engine.event(&p, on(A4));
        render(&mut engine, &p, 0.5);
        engine.event(&p, on(A4 + 12));
        render(&mut engine, &p, 0.45);
        // Half of the way is 6 semitones.
        let halfway = frequency(&render(&mut engine, &p, 0.1));
        assert!((halfway - 622.0).abs() < 25.0, "{halfway}");
        render(&mut engine, &p, 0.5);
        assert!((frequency(&render(&mut engine, &p, 0.5)) - 880.0).abs() < 3.0);
    }

    #[test]
    fn sources_modulate_and_via_scales() {
        let (mut engine, mut p) = setup();
        // An octave of the 96 semitones.
        connect(&mut p, Source::Macro3, dest::OSC, 0.125);
        engine.event(&p, on(A4));
        for (value, wheel, via, hz) in [
            (0.0, 0.0, Source::Off, 440.0),
            (1.0, 0.0, Source::Off, 880.0),
            (1.0, 0.0, Source::Wheel, 440.0),
            (1.0, 1.0, Source::Wheel, 880.0),
        ] {
            set(&mut p.macros[2].value, value);
            choose(&mut p.slots[1].via, via);
            engine.event(&p, cc(control_change::MODULATION_MSB, wheel));
            render(&mut engine, &p, 0.1);
            let heard = frequency(&render(&mut engine, &p, 1.0));
            assert!((heard - hz).abs() < 2.0, "{heard} Hz instead of {hz}");
        }
        assert_eq!(engine.values[dest::OSC], 12.0);
    }

    #[test]
    fn cutoff_tracks_the_keys() {
        let (mut engine, mut p) = setup();
        choose(&mut p.slots[0].source, Source::Off);
        connect(&mut p, Source::Key, dest::FILTER, 1.0);
        for note in [36, 60, 72] {
            engine.event(&p, on(note));
            render(&mut engine, &p, 0.05);
            let cutoff = engine.values[dest::FILTER];
            assert!((cutoff - (90.0 + note as f32 - 60.0)).abs() < 1e-3, "{cutoff}");
        }
    }

    #[test]
    fn synced_lfos_follow_the_song() {
        let (mut engine, mut p) = setup();
        // Steps of a 16th; the 7th is the only one that is on.
        for (i, step) in p.lfo[2].steps.iter_mut().enumerate() {
            set(&mut step.level, if i == 6 { 1.0 } else { 0.0 });
        }
        connect(&mut p, Source::Lfo3, dest::FX, 0.5);
        for (beats, on) in [(1.3, false), (1.6, true), (5.6, true), (1.8, false)] {
            let mut buf = [[0.0; 32]; 2];
            let [l, r] = &mut buf;
            engine.render(&p, Position { tempo: 97.0, beats: Some(beats) }, l, r);
            assert_eq!(engine.values[dest::FX] > 0.85, on, "at {beats}");
        }
    }

    #[test]
    fn modulation_oscillator_modes() {
        // At the same pitch as the sine it modulates, an octave higher.
        for (mode, target, changes) in [
            (ModOscMode::Ring, ModOscTarget::All, true),
            (ModOscMode::Phase, ModOscTarget::Osc1, true),
            (ModOscMode::Phase, ModOscTarget::Osc2, false),
            (ModOscMode::Position, ModOscTarget::All, true),
            (ModOscMode::Filter, ModOscTarget::All, true),
        ] {
            let (mut engine, mut p) = setup();
            choose(&mut p.filter[0].kind, FilterKind::Lowpass12);
            set(&mut p.filter[0].cutoff, 69.0);
            choose(&mut p.mod_osc.mode, mode);
            choose(&mut p.mod_osc.target, target);
            set(&mut p.mod_osc.pitch, 12.0);
            set(&mut p.mod_osc.amount, 0.7);
            engine.event(&p, on(A4));
            let out = render(&mut engine, &p, 1.0);
            let out = &out[24_000..];
            let overtones = amplitude(out, 1320.0) / amplitude(out, 440.0);
            assert_eq!(overtones > 0.02, changes, "{mode:?}: {overtones}");
        }
    }

    #[test]
    fn filters_are_routed() {
        // Filter 1 only lets the highs through, filter 2 only the lows.
        for (route, series, mix, heard) in
            [(0.0, 0.0, 0.0, false), (1.0, 0.0, 1.0, true), (0.0, 0.0, 1.0, false), (0.0, 1.0, 1.0, false)]
        {
            let (mut engine, mut p) = setup();
            choose(&mut p.filter[0].kind, FilterKind::Highpass24);
            choose(&mut p.filter[1].kind, FilterKind::Lowpass24);
            set(&mut p.filter[0].cutoff, 110.0);
            set(&mut p.filter[1].cutoff, 110.0);
            set(&mut p.osc[0].route, route);
            set(&mut p.series, series);
            set(&mut p.filter_mix, mix);
            choose(&mut p.slots[0].source, Source::Off);
            engine.event(&p, on(A4));
            assert_eq!(peak(&render(&mut engine, &p, 1.0)[24_000..]) > 0.1, heard, "{route} {series} {mix}");
        }
    }

    /// Random patches with everything on and most knobs at one end.
    #[test]
    fn stays_bounded_at_extreme_settings() {
        for seed in 1..60u32 {
            let (mut engine, mut p) = setup();
            let mut rng = crate::voice::Rng(seed.wrapping_mul(0x9E37_79B9));
            let mut any = |count: usize| (rng.next() * 0.999 * count as f32) as usize;
            for osc in &mut p.osc {
                choose(&mut osc.table, Table::from_index(any(8)));
                choose(&mut osc.mode, OscMode::from_index(any(3)));
                for param in [&mut osc.pitch, &mut osc.position, &mut osc.intensity, &mut osc.amp, &mut osc.route] {
                    let value = param.preview_plain(any(3) as f32 / 2.0);
                    set(param, value);
                }
            }
            for i in 0..2 {
                choose(&mut p.filter[i].kind, FilterKind::from_index(any(10)));
                choose(&mut p.insert[i].kind, InsertKind::from_index(any(7)));
                choose(&mut p.fx[i].kind, FxKind::from_index(any(8)));
                let (filter, fx) = (&mut p.filter[i], &mut p.fx[i]);
                for param in [&mut filter.cutoff, &mut filter.resonance, &mut filter.drive, &mut fx.mix, &mut fx.a, &mut fx.b, &mut fx.c] {
                    let value = param.preview_plain(any(3) as f32 / 2.0);
                    set(param, value);
                }
            }
            choose(&mut p.mod_osc.mode, ModOscMode::from_index(any(4)));
            set(&mut p.mod_osc.amount, 1.0);
            set(&mut p.noise_amp, 1.0);
            set(&mut p.feedback_amp, 1.0);
            set(&mut p.series, 1.0);
            set(&mut p.filter_mix, 0.5);
            connect(&mut p, Source::Lfo1, dest::FILTER, 1.0);
            for note in [0, 60, 127] {
                engine.event(&p, on(note));
            }
            let loudest = peak(&render(&mut engine, &p, 1.0));
            assert!(loudest < 60.0, "seed {seed}: {loudest}");
        }
    }

    /// Run with `--ignored --nocapture` in release mode.
    #[test]
    #[ignore = "a benchmark"]
    fn load() {
        for unison in [1, 8] {
            let (mut engine, mut p) = setup();
            p.voice.unison = IntParam::new("", unison, IntRange::Linear { min: 1, max: 8 });
            for osc in &mut p.osc {
                set(&mut osc.amp, 0.5);
                set(&mut osc.position, 0.5);
            }
            choose(&mut p.filter[0].kind, FilterKind::Lowpass24);
            choose(&mut p.filter[1].kind, FilterKind::Acid);
            set(&mut p.filter_mix, 0.5);
            choose(&mut p.fx[0].kind, FxKind::Chorus);
            choose(&mut p.fx[1].kind, FxKind::Reverb);
            (0..16).for_each(|i| engine.event(&p, on(40 + 3 * i)));
            let start = std::time::Instant::now();
            render(&mut engine, &p, 5.0);
            println!("16 voices, unison {unison}: {:.1} % of a core", start.elapsed().as_secs_f32() / 5.0 * 100.0);
        }
    }
}
