//! Turns notes into sound: voices that read the sample at different speeds.

use nih_plug::prelude::*;
use std::sync::Arc;

use crate::sample::{Frame, Sample};
use crate::{Mode, SamplerParams};

const POLYPHONY: usize = 16;
/// More than can sound, so that a stolen voice can fade out.
const VOICES: usize = 2 * POLYPHONY;
/// Voices end below this level. Decay and release times are the time to get here.
const SILENCE: f32 = 0.001;
/// Fade-out of stolen voices and at the end of the sample.
const DECLICK_MS: f32 = 4.0;
const MIN_LENGTH: f64 = 16.0;
const BEND_SEMITONES: f32 = 2.0;
/// How much the level may be changed to stay the same in a loop.
const MAX_LEVELING: f32 = 8.0;

#[derive(Clone, Copy, Default, PartialEq)]
enum Stage {
    #[default]
    Off,
    Attack,
    Decay,
    Release,
    /// Fading out quickly to make room for another voice.
    Cut,
}

#[derive(Clone, Copy, Default)]
struct Voice {
    stage: Stage,
    level: f32,
    channel: u8,
    note: u8,
    velocity: f32,
    /// The key is down.
    held: bool,
    /// Notes played before this one.
    age: u64,
    /// In frames of the sample.
    pos: f64,
}

/// Envelope settings, per sample: a step for the attack, otherwise factors.
struct Envelope {
    attack: f32,
    decay: f32,
    sustain: f32,
    release: f32,
    cut: f32,
}

/// The part of the sample to play, in frames.
pub struct Region {
    pub start: f64,
    pub loop_start: f64,
    pub end: f64,
    /// Length of the crossfade before `end`.
    pub fade: f64,
    looped: bool,
    /// The level at the loop start, which the whole loop is brought to.
    level: f32,
}

impl Region {
    pub fn new(p: &SamplerParams, sample: &Sample) -> Self {
        let frame = |param: &FloatParam| param.value() as f64 * sample.len() as f64;
        let start = frame(&p.start);
        let end = frame(&p.end).max(start + MIN_LENGTH);
        let loop_start = frame(&p.loop_start).min(end - MIN_LENGTH);
        // It fades to what comes before the loop start.
        let fade = ((end - loop_start) * p.crossfade.value() as f64).min(loop_start);
        let looped = p.mode.value() == Mode::Loop;
        Self { start, loop_start, end, fade, looped, level: sample.level(loop_start) }
    }
}

impl Voice {
    fn sounding(&self) -> bool {
        !matches!(self.stage, Stage::Off | Stage::Cut)
    }

    fn next(&mut self, sample: &Sample, region: &Region, env: &Envelope, speed: f32, declick: f32) -> Option<Frame> {
        match self.stage {
            Stage::Off => return None,
            Stage::Attack => {
                self.level += env.attack;
                if self.level >= 1.0 {
                    self.level = 1.0;
                    self.stage = Stage::Decay;
                }
            }
            Stage::Decay => self.level = env.sustain + (self.level - env.sustain) * env.decay,
            Stage::Release => self.level *= env.release,
            Stage::Cut => self.level *= env.cut,
        }
        let length = region.end - region.loop_start;
        if region.looped && self.pos >= region.end {
            self.pos = region.loop_start + (self.pos - region.end) % length;
        }
        let faded_out = matches!(self.stage, Stage::Release | Stage::Cut) && self.level < SILENCE;
        if faded_out || self.pos >= region.end {
            *self = Self::default();
            return None;
        }

        let mut frame = sample.read(self.pos, speed);
        let mut gain = self.level * self.velocity;
        if region.looped && self.pos >= region.loop_start {
            // Otherwise the decay of the note would be heard as a pulse.
            let leveling = |pos| (region.level / sample.level(pos)).clamp(1.0 / MAX_LEVELING, MAX_LEVELING);
            frame = frame.map(|x| x * leveling(self.pos));
            let into_fade = self.pos - (region.end - region.fade);
            if into_fade > 0.0 {
                let mix = (into_fade / region.fade) as f32;
                let pos = self.pos - length;
                let other = sample.read(pos, speed).map(|x| x * leveling(pos));
                frame = [0, 1].map(|c| frame[c] + (other[c] - frame[c]) * mix);
            }
        } else if !region.looped {
            let samples_left = (region.end - self.pos) as f32 / speed;
            gain *= (samples_left / declick).min(1.0);
        }
        self.pos += speed as f64;
        Some(frame.map(|x| x * gain))
    }
}

pub struct Engine {
    pub sr: f32,
    pub sample: Arc<Sample>,
    voices: [Voice; VOICES],
    notes_played: u64,
    bend: f32,
    pedal: bool,
}

impl Default for Engine {
    fn default() -> Self {
        Self {
            sr: 48_000.0,
            sample: Arc::default(),
            voices: Default::default(),
            notes_played: 0,
            bend: 0.0,
            pedal: false,
        }
    }
}

impl Engine {
    pub fn reset(&mut self) {
        self.voices = Default::default();
        self.bend = 0.0;
        self.pedal = false;
    }

    /// Whether any voice is sounding.
    pub fn active(&self) -> bool {
        self.voices.iter().any(|v| v.stage != Stage::Off)
    }

    pub fn event(&mut self, p: &SamplerParams, event: NoteEvent<()>) {
        match event {
            NoteEvent::NoteOn { channel, note, velocity, .. } => self.note_on(p, channel, note, velocity),
            NoteEvent::NoteOff { channel, note, .. } => {
                self.voices_of(channel, note).for_each(|v| v.held = false);
            }
            NoteEvent::Choke { channel, note, .. } => {
                self.voices_of(channel, note).for_each(|v| v.stage = Stage::Cut);
            }
            NoteEvent::MidiPitchBend { value, .. } => self.bend = (value * 2.0 - 1.0) * BEND_SEMITONES,
            NoteEvent::MidiCC { cc: control_change::DAMPER_PEDAL, value, .. } => self.pedal = value >= 0.5,
            NoteEvent::MidiCC { cc: control_change::ALL_SOUND_OFF | control_change::ALL_NOTES_OFF, .. } => {
                self.voices.iter_mut().filter(|v| v.sounding()).for_each(|v| v.stage = Stage::Cut);
            }
            _ => {}
        }
    }

    fn voices_of(&mut self, channel: u8, note: u8) -> impl Iterator<Item = &mut Voice> {
        self.voices.iter_mut().filter(move |v| v.sounding() && v.channel == channel && v.note == note)
    }

    fn note_on(&mut self, p: &SamplerParams, channel: u8, note: u8, velocity: f32) {
        if self.voices.iter().filter(|v| v.sounding()).count() == POLYPHONY {
            // Steal the oldest voice, preferably of a released key.
            let oldest = self.voices.iter_mut().filter(|v| v.sounding()).min_by_key(|v| (v.held, v.age));
            oldest.unwrap().stage = Stage::Cut;
        }
        // Voices that are off have a level of 0.
        let free = self.voices.iter_mut().filter(|v| !v.sounding()).min_by(|a, b| a.level.total_cmp(&b.level));
        *free.unwrap() = Voice {
            stage: Stage::Attack,
            level: 0.0,
            channel,
            note,
            velocity,
            held: true,
            age: self.notes_played,
            pos: Region::new(p, &self.sample).start,
        };
        self.notes_played += 1;
    }

    pub fn render(&mut self, p: &SamplerParams, left: &mut [f32], right: &mut [f32]) {
        left.fill(0.0);
        right.fill(0.0);
        if self.sample.len() == 0 {
            return;
        }

        let region = Region::new(p, &self.sample);
        let samples = |ms: f32| ms * self.sr / 1000.0;
        let env = Envelope {
            attack: 1.0 / samples(p.attack.value()),
            decay: SILENCE.powf(1.0 / samples(p.decay.value())),
            sustain: p.sustain.value(),
            release: SILENCE.powf(1.0 / samples(p.release.value())),
            cut: SILENCE.powf(1.0 / samples(DECLICK_MS)),
        };
        let transpose = self.bend + p.tune.value() / 100.0 - p.root.value() as f32;
        let releases = p.mode.value() != Mode::OneShot && !self.pedal;

        for voice in &mut self.voices {
            if releases && !voice.held && voice.sounding() {
                voice.stage = Stage::Release;
            }
            let speed = 2f32.powf((voice.note as f32 + transpose) / 12.0) * self.sample.sr / self.sr;
            for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                let Some(frame) = voice.next(&self.sample, &region, &env, speed, samples(DECLICK_MS)) else { break };
                *l += frame[0];
                *r += frame[1];
            }
        }
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let gain = p.gain.smoothed.next();
            *l *= gain;
            *r *= gain;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;
    const A4: u8 = 69;

    /// A second of a 440 Hz sine, with A4 as the root.
    fn setup(mode: Mode) -> (Engine, SamplerParams) {
        let audio = (0..48_000).map(|i| [(std::f32::consts::TAU * ((440.0 * i as f32 / SR) % 1.0)).sin(); 2]);
        let engine = Engine { sample: Arc::new(Sample::new(audio.collect(), SR)), ..Default::default() };
        let mut p = SamplerParams::default();
        p.root = IntParam::new("Root", A4 as i32, IntRange::Linear { min: 0, max: 127 });
        p.mode = EnumParam::new("Mode", mode);
        p.gain.smoothed.reset(1.0);
        (engine, p)
    }

    fn render(engine: &mut Engine, p: &SamplerParams, seconds: f32) -> Vec<f32> {
        let mut left = vec![0.0; (seconds * SR) as usize];
        let mut right = left.clone();
        for (l, r) in left.chunks_mut(100).zip(right.chunks_mut(100)) {
            engine.render(p, l, r);
        }
        assert_eq!(left, right);
        left
    }

    fn off(note: u8) -> NoteEvent<()> {
        NoteEvent::NoteOff { timing: 0, voice_id: None, channel: 0, note, velocity: 0.0 }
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

    #[test]
    fn keys_set_the_pitch() {
        for (note, sample_sr, bend, freq) in
            [(A4, SR, 0.5, 440.0), (A4 - 12, SR, 0.5, 220.0), (A4 + 7, SR, 0.5, 659.3), (A4, 24_000.0, 0.5, 220.0), (A4, SR, 1.0, 493.9)]
        {
            let (mut engine, p) = setup(Mode::Loop);
            Arc::get_mut(&mut engine.sample).unwrap().sr = sample_sr;
            engine.note_on(&p, 0, note, 1.0);
            engine.event(&p, NoteEvent::MidiPitchBend { timing: 0, channel: 0, value: bend });
            let heard = frequency(&render(&mut engine, &p, 1.0));
            assert!((heard - freq).abs() < 2.0, "note {note}: {heard} Hz instead of {freq}");
        }
    }

    #[test]
    fn modes_differ_in_when_the_note_ends() {
        for (mode, after_release, at_the_end) in
            [(Mode::OneShot, true, false), (Mode::Gate, false, false), (Mode::Loop, false, true)]
        {
            let (mut engine, p) = setup(mode);
            engine.note_on(&p, 0, A4, 1.0);
            render(&mut engine, &p, 0.1);
            engine.event(&p, off(A4));
            render(&mut engine, &p, 0.5);
            assert_eq!(engine.active(), after_release);

            engine.reset();
            engine.note_on(&p, 0, A4, 1.0);
            render(&mut engine, &p, 1.5);
            assert_eq!(engine.active(), at_the_end);
        }
    }

    #[test]
    fn pedal_holds_released_keys() {
        let (mut engine, p) = setup(Mode::Loop);
        let pedal = |value| NoteEvent::MidiCC { timing: 0, channel: 0, cc: control_change::DAMPER_PEDAL, value };
        engine.event(&p, pedal(1.0));
        engine.note_on(&p, 0, A4, 1.0);
        engine.event(&p, off(A4));
        assert!(peak(&render(&mut engine, &p, 2.0)[90_000..]) > 0.9);
        engine.event(&p, pedal(0.0));
        render(&mut engine, &p, 0.5);
        assert!(!engine.active());
    }

    #[test]
    fn no_clicks() {
        // The steepest a 440 Hz sine gets.
        let slope = std::f32::consts::TAU * 440.0 / SR;
        for mode in [Mode::OneShot, Mode::Loop] {
            let (mut engine, mut p) = setup(mode);
            // Neither point is at a zero crossing.
            p.end = FloatParam::new("End", 0.90123, FloatRange::Linear { min: 0.0, max: 1.0 });
            let snapped = engine.sample.snap_loop_start(0.5, 0.90123);
            p.loop_start = FloatParam::new("Loop", snapped, FloatRange::Linear { min: 0.0, max: 1.0 });
            engine.note_on(&p, 0, A4, 1.0);
            let out = render(&mut engine, &p, 3.0);
            assert!(largest_step(&out) < slope * 1.1, "{}", largest_step(&out));
            if mode == Mode::Loop {
                assert!(out[1000..].chunks(480).all(|x| (peak(x) - 1.0).abs() < 0.02), "level dips in the loop");
            }
        }
    }

    #[test]
    fn loop_of_a_decaying_note_does_not_pulse() {
        // Loses 17 dB a second. As a steady note it's evened out, but a rhythm isn't.
        for (rhythm, pulses) in [(false, false), (true, true)] {
            let (mut engine, p) = setup(Mode::Loop);
            let audio = (0..48_000).map(|i| {
                let t = i as f32 / SR;
                let freq = if rhythm { 440.0 + 220.0 * (t * 8.0).floor() } else { 440.0 };
                [(-2.0 * t).exp() * (std::f32::consts::TAU * ((freq * t) % 1.0)).sin(); 2]
            });
            engine.sample = Arc::new(Sample::new(audio.collect(), SR));
            engine.note_on(&p, 0, A4, 1.0);
            let out = render(&mut engine, &p, 3.0);
            let peaks: Vec<f32> = out[30_000..].chunks(480).map(peak).collect();
            let (low, high) = peaks.iter().fold((9.0f32, 0.0f32), |(l, h), &x| (l.min(x), h.max(x)));
            assert_eq!(high / low > 1.15, pulses, "{low}..{high}");
        }
    }

    #[test]
    fn steals_the_oldest_voice_without_a_click() {
        let (mut engine, p) = setup(Mode::Loop);
        for _ in 0..=POLYPHONY {
            engine.note_on(&p, 0, A4, 0.05);
            render(&mut engine, &p, 0.02);
        }
        let sounding: Vec<u64> = engine.voices.iter().filter(|v| v.sounding()).map(|v| v.age).collect();
        assert_eq!(sounding.len(), POLYPHONY);
        assert!(!sounding.contains(&0));
        // Far more at once than there are voices.
        for note in 0..=127 {
            engine.note_on(&p, 0, note, 1.0);
        }
        assert!(render(&mut engine, &p, 0.5).iter().all(|x| x.is_finite()));
    }

    #[test]
    fn any_marker_order_is_safe() {
        for mode in [Mode::OneShot, Mode::Loop] {
            for (start, loop_start, end) in [(1.0, 0.0, 0.0), (0.0, 1.0, 0.5), (1.0, 1.0, 1.0), (0.0, 0.0, 0.0)] {
                let (mut engine, mut p) = setup(mode);
                let at = |x| FloatParam::new("", x, FloatRange::Linear { min: 0.0, max: 1.0 });
                (p.start, p.loop_start, p.end) = (at(start), at(loop_start), at(end));
                for note in [0, A4, 127] {
                    engine.note_on(&p, 0, note, 1.0);
                }
                assert!(render(&mut engine, &p, 0.2).iter().all(|x| x.is_finite() && x.abs() < 4.0));
            }
        }
    }

    #[test]
    fn silent_without_a_sample() {
        let (_, p) = setup(Mode::Loop);
        let mut engine = Engine::default();
        engine.note_on(&p, 0, A4, 1.0);
        assert_eq!(peak(&render(&mut engine, &p, 0.1)), 0.0);
    }
}
