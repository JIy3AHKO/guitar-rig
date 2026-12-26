//! The physics: hammers strike tines, which swing past magnetic pickups.
//!
//! The numbers come from measuring recordings of a Rhodes Mark I (1977). Lengths are
//! relative to the usual distance between tine and pickup.

use nih_plug::prelude::*;
use std::f32::consts::TAU;

use crate::EPianoParams;

const KEYS: usize = 128;
/// Knobs are followed in steps of this many samples.
const BLOCK: usize = 64;
/// Ways in which a tine vibrates at once. The first is the note, the others the "ting".
const MODES: usize = 4;
/// Their frequencies, relative to the first.
const RATIO: [f32; MODES] = [1.0, 2.52, 7.26, 19.9];
/// How fast they swing after a hard blow, relative to the first.
const LEVEL: [f32; MODES] = [1.0, 0.1, 0.015, 0.1];
/// The note at which the higher ones take a second to fade out, in Hz.
const LASTING: [f32; MODES] = [0.0, 140.0, 300.0, 100.0];
/// Tines that swing less are at rest.
const SILENCE: f32 = 1.0e-5;
const BEND_SEMITONES: f32 = 2.0;
/// Leaves room for hard chords.
const GAIN: f32 = 1.0 / 1000.0;

/// A blow of the hammer that is under way.
#[derive(Clone, Copy, Default)]
struct Blow {
    samples_left: u32,
    samples: u32,
    /// What it adds to the velocities.
    strength: [f32; MODES],
}

/// Every key has its own, so a note that is struck again adds to what still rings.
#[derive(Clone, Copy, Default)]
struct Tine {
    /// The key is down.
    held: bool,
    /// Moving, or about to.
    active: bool,
    blow: Blow,
    /// By mode, relative to its frequency so that both have the same amplitude.
    velocity: [f32; MODES],
    position: [f32; MODES],
}

impl Tine {
    fn strike(&mut self, p: &EPianoParams, sr: f32, hz: f32, velocity: f32) {
        let speed = velocity.powf(1.3);
        // The hammer is in contact for a part of the cycle: the harder it is and hits,
        // the shorter, and the more of the high modes it excites.
        let contact = 0.2 * 0.15f32.powf(p.hammer.value()) * speed.max(0.01).powf(-0.2);
        let samples = (contact / hz * sr).round().max(2.0) as u32;
        // Low tines are longer and swing further.
        let swing = 650.0 / (hz + 40.0) * speed;
        let tine = (2.0 * p.tine.value()).powi(2);
        let strength = std::array::from_fn(|i| match i {
            0 => swing,
            1 => swing * LEVEL[i] * tine * speed,
            _ => swing * LEVEL[i] * tine,
        });
        self.blow = Blow { samples_left: samples, samples, strength };
        self.held = true;
        self.active = true;
    }

    /// Adds a block to `out`. `damper` is how firmly the dampers are down.
    fn render(&mut self, cx: &Context, hz: f32, damper: f32, out: &mut [f32]) {
        let damping = if self.held { 0.0 } else { damper / (0.3 * (262.0 / hz).powf(0.3)) };
        let mut turn = [[0.0; MODES]; 2];
        for i in 0..MODES {
            let cycles = hz * RATIO[i] / cx.sr;
            // Modes that are too high for the sample rate stay silent.
            if cycles < 0.45 {
                let seconds = match i {
                    0 => 17.0 * (262.0 / hz).powf(0.7),
                    _ => (LASTING[i] / hz).powf(1.5).min(1.5),
                };
                // To -60 dB.
                let decay = 0.001f32.powf((1.0 / (seconds * cx.decay) + damping) / cx.sr);
                let (sin, cos) = (TAU * cycles).sin_cos();
                turn[0][i] = decay * cos;
                turn[1][i] = decay * sin;
            }
        }
        let [cos, sin] = turn;
        // Higher tines are faster. The low ones are set up to be about as loud.
        let gain = (hz + 80.0) * GAIN;

        for (s, out) in out.iter_mut().enumerate() {
            let mut force = 0.0;
            if self.blow.samples_left > 0 {
                self.blow.samples_left -= 1;
                let n = self.blow.samples as f32;
                force = (1.0 - (TAU * (self.blow.samples_left as f32 + 0.5) / n).cos()) / n;
            }
            // The hammer also takes away from what was left of the last note.
            let kept = 1.0 - 0.7 * force;
            let (mut velocity, mut position) = (0.0, 0.0);
            for i in 0..MODES {
                let v = self.velocity[i] * kept + self.blow.strength[i] * force;
                let x = self.position[i] * kept;
                self.velocity[i] = v * cos[i] - x * sin[i];
                self.position[i] = x * cos[i] + v * sin[i];
                velocity += self.velocity[i];
                position += self.position[i] / RATIO[i];
            }
            // The voltage is the change of the magnetic flux, which is 1 / sqrt(1 + u²)
            // around the tip of the pickup.
            let u = position * cx.closeness[s] + cx.offset[s];
            let slope = u / ((1.0 + u * u) * (1.0 + u * u).sqrt());
            *out += slope * velocity * cx.closeness[s] * gain;
        }

        let swing = (0..MODES).map(|i| self.velocity[i].abs() + self.position[i].abs()).sum::<f32>();
        self.active = self.blow.samples_left > 0 || swing > SILENCE;
    }
}

/// What the tines need to know in a block.
struct Context {
    sr: f32,
    decay: f32,
    /// How far the tines at rest are from the middle of the pickups, relative to the distance.
    offset: [f32; BLOCK],
    /// One over the distance.
    closeness: [f32; BLOCK],
}

pub struct Engine {
    pub sr: f32,
    tines: [Tine; KEYS],
    bend: f32,
    /// From 0 to 1: it can be half down.
    pedal: f32,
    /// Of the tremolo, in cycles.
    phase: f32,
}

impl Default for Engine {
    fn default() -> Self {
        Self { sr: 48_000.0, tines: [Tine::default(); KEYS], bend: 0.0, pedal: 0.0, phase: 0.0 }
    }
}

impl Engine {
    pub fn reset(&mut self) {
        *self = Self { sr: self.sr, ..Self::default() };
    }

    /// Whether anything is sounding.
    pub fn active(&self) -> bool {
        self.tines.iter().any(|t| t.active)
    }

    fn frequency(&self, note: usize) -> f32 {
        util::f32_midi_note_to_freq(note as f32 + self.bend)
    }

    pub fn event(&mut self, p: &EPianoParams, event: NoteEvent<()>) {
        match event {
            NoteEvent::NoteOn { note, velocity, .. } => {
                let hz = self.frequency(note as usize);
                self.tines[note as usize].strike(p, self.sr, hz, velocity);
            }
            NoteEvent::NoteOff { note, .. } | NoteEvent::Choke { note, .. } => self.tines[note as usize].held = false,
            NoteEvent::MidiPitchBend { value, .. } => self.bend = (value * 2.0 - 1.0) * BEND_SEMITONES,
            NoteEvent::MidiCC { cc: control_change::DAMPER_PEDAL, value, .. } => self.pedal = value,
            NoteEvent::MidiCC { cc: control_change::ALL_SOUND_OFF | control_change::ALL_NOTES_OFF, .. } => {
                self.pedal = 0.0;
                self.tines.iter_mut().for_each(|t| t.held = false);
            }
            _ => {}
        }
    }

    pub fn render(&mut self, p: &EPianoParams, left: &mut [f32], right: &mut [f32]) {
        for (left, right) in left.chunks_mut(BLOCK).zip(right.chunks_mut(BLOCK)) {
            let n = left.len();
            let mut cx = Context { sr: self.sr, decay: p.decay.value(), offset: [0.0; BLOCK], closeness: [0.0; BLOCK] };
            p.offset.smoothed.next_block(&mut cx.offset, n);
            p.distance.smoothed.next_block(&mut cx.closeness, n);
            cx.closeness[..n].iter_mut().for_each(|d| *d = 1.0 / *d);

            left.fill(0.0);
            for note in 0..KEYS {
                if self.tines[note].active {
                    let hz = self.frequency(note);
                    self.tines[note].render(&cx, hz, 1.0 - self.pedal, left);
                }
            }

            // The sound goes from side to side.
            let step = p.tremolo_rate.value() / self.sr;
            for (l, r) in left.iter_mut().zip(right) {
                self.phase = (self.phase + step).fract();
                let depth = p.tremolo.smoothed.next();
                let side = (TAU * self.phase).sin();
                let x = *l * p.gain.smoothed.next();
                *l = x * (1.0 - depth * (0.5 - 0.5 * side)).sqrt();
                *r = x * (1.0 - depth * (0.5 + 0.5 * side)).sqrt();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;
    const A4: u8 = 69;

    fn set(param: &mut FloatParam, value: f32) {
        *param = FloatParam::new("", value, FloatRange::Linear { min: 0.0, max: 10.0 });
        param.smoothed.reset(value);
    }

    fn setup() -> (Engine, EPianoParams) {
        let mut p = EPianoParams::default();
        for param in [&mut p.offset, &mut p.distance, &mut p.gain, &mut p.tremolo] {
            param.smoothed.reset(param.value());
        }
        (Engine { sr: SR, ..Engine::default() }, p)
    }

    fn on(note: u8, velocity: f32) -> NoteEvent<()> {
        NoteEvent::NoteOn { timing: 0, voice_id: None, channel: 0, note, velocity }
    }

    fn off(note: u8) -> NoteEvent<()> {
        NoteEvent::NoteOff { timing: 0, voice_id: None, channel: 0, note, velocity: 0.0 }
    }

    /// Both channels, in host blocks of an odd size.
    fn render_stereo(engine: &mut Engine, p: &EPianoParams, seconds: f32) -> (Vec<f32>, Vec<f32>) {
        let mut left = vec![0.0; (seconds * engine.sr) as usize];
        let mut right = left.clone();
        for (l, r) in left.chunks_mut(100).zip(right.chunks_mut(100)) {
            engine.render(p, l, r);
        }
        assert!(left.iter().chain(&right).all(|x| x.is_finite()));
        (left, right)
    }

    fn render(engine: &mut Engine, p: &EPianoParams, seconds: f32) -> Vec<f32> {
        render_stereo(engine, p, seconds).0
    }

    fn peak(x: &[f32]) -> f32 {
        x.iter().fold(0.0, |m, x| m.max(x.abs()))
    }

    /// The amplitude of one frequency, in dB.
    fn level(x: &[f32], sr: f32, hz: f32) -> f32 {
        let tau = std::f64::consts::TAU;
        let (mut re, mut im) = (0.0, 0.0);
        for (i, sample) in x.iter().enumerate() {
            let window = 1.0 - (tau * i as f64 / x.len() as f64).cos();
            let (sin, cos) = (tau * hz as f64 * i as f64 / sr as f64).sin_cos();
            re += *sample as f64 * cos * window;
            im += *sample as f64 * sin * window;
        }
        20.0 * (re.hypot(im) * 2.0 / x.len() as f64).log10() as f32
    }

    /// The levels of the first harmonics once the attack is over.
    fn harmonics(p: &EPianoParams, note: u8, velocity: f32) -> [f32; 3] {
        let mut engine = Engine { sr: SR, ..Engine::default() };
        engine.event(p, on(note, velocity));
        let out = &render(&mut engine, p, 1.0)[24_000..];
        [1.0, 2.0, 3.0].map(|h| level(out, SR, h * util::midi_note_to_freq(note)))
    }

    #[test]
    fn keys_and_bend_set_the_frequency_at_any_sample_rate() {
        for (sr, note, bend, hz) in [(44_100.0, A4, 0.5, 440.0), (192_000.0, A4 - 24, 0.5, 110.0), (SR, A4, 1.0, 493.9)] {
            let (mut engine, p) = setup();
            engine.sr = sr;
            engine.event(&p, on(A4 - 1, 0.0));
            engine.event(&p, NoteEvent::MidiPitchBend { timing: 0, channel: 0, value: bend });
            engine.event(&p, on(note, 0.3));
            let out = render(&mut engine, &p, 2.0);
            let there = level(&out, sr, hz);
            assert!(there > -45.0 && there > level(&out, sr, hz * 1.01).max(level(&out, sr, hz * 0.99)) + 20.0);
        }
    }

    #[test]
    fn hard_blows_and_close_pickups_bark() {
        let (_, mut p) = setup();
        let bark = |p: &EPianoParams, velocity| {
            let [first, _, third] = harmonics(p, 45, velocity);
            third - first
        };
        let soft = bark(&p, 0.2);
        assert!(soft < -20.0 && bark(&p, 0.9) > soft + 20.0);
        set(&mut p.distance, 0.4);
        assert!(bark(&p, 0.2) > soft + 10.0);
    }

    #[test]
    fn a_centered_pickup_gives_the_octave() {
        let (_, mut p) = setup();
        set(&mut p.offset, 0.0);
        let [first, second, _] = harmonics(&p, 60, 0.5);
        assert!(second > first + 60.0, "{first} {second}");
    }

    #[test]
    fn dampers_stop_notes_and_the_pedal_lifts_them() {
        let (mut engine, p) = setup();
        let pedal = |value| NoteEvent::MidiCC { timing: 0, channel: 0, cc: control_change::DAMPER_PEDAL, value };
        let mut left_after = |down| {
            engine.event(&p, pedal(down));
            engine.event(&p, on(A4, 0.8));
            engine.event(&p, off(A4));
            peak(&render(&mut engine, &p, 0.5)[20_000..])
        };
        let (up, half, down) = (left_after(0.0), left_after(0.5), left_after(1.0));
        assert!(up < 0.001 && half > 10.0 * up && down > 10.0 * half, "{up} {half} {down}");
        engine.event(&p, pedal(0.0));
        render(&mut engine, &p, 1.5);
        assert!(!engine.active());
    }

    #[test]
    fn repeated_notes_do_not_build_up() {
        let (mut engine, p) = setup();
        let mut blow = || {
            engine.event(&p, on(A4 - 12, 0.5));
            peak(&render(&mut engine, &p, 0.13))
        };
        let first = blow();
        let loudest = (0..30).map(|_| blow()).fold(0.0, f32::max);
        assert!(loudest < 1.6 * first, "{loudest} after {first}");
    }

    #[test]
    fn does_not_alias() {
        let (mut engine, mut p) = setup();
        set(&mut p.distance, 0.34);
        engine.event(&p, on(105, 1.0));
        let out = render(&mut engine, &p, 1.0);
        // Harmonics above Nyquist would be mirrored to these.
        for harmonic in 8..13 {
            let alias = level(&out, SR, SR - 3520.0 * harmonic as f32) - level(&out, SR, 3520.0);
            assert!(alias < -80.0, "{alias} dB from harmonic {harmonic}");
        }
    }

    #[test]
    fn tremolo_goes_from_side_to_side() {
        let (mut engine, mut p) = setup();
        engine.event(&p, on(A4, 0.8));
        let (left, right) = render_stereo(&mut engine, &p, 0.2);
        assert_eq!(left, right);
        set(&mut p.tremolo, 1.0);
        engine.phase = 0.0;
        // Turns at a quarter and three quarters of the 200 ms cycle.
        let (left, right) = render_stereo(&mut engine, &p, 0.2);
        let around = |x: &[f32], at: usize| peak(&x[at - 200..at + 200]);
        assert!(around(&left, 2400) > 10.0 * around(&right, 2400));
        assert!(around(&right, 7200) > 10.0 * around(&left, 7200));
    }
}
