//! One note: oscillators → filters and inserts → level.

use nih_plug::prelude::util;
use pedal::filters::OnePoleLp;
use std::f32::consts::{FRAC_PI_4, SQRT_2, TAU};

use crate::engine::Context;
use crate::filter::{Filter, Ramp};
use crate::insert::Insert;
use crate::modulation::{Envelope, Source, Sources};
use crate::params::{dest, InsertPlace, ModOscMode, ModOscTarget, OscMode, ENVS, LFOS, MAX_UNISON, OSCS};
use crate::wavetable::{FRAMES, HARMONICS, LEVELS, TABLES};
use crate::{Frame, BLOCK};

/// Fade-out of stolen voices.
const CUT_MS: f32 = 4.0;
/// Leaves room for chords.
const GAIN: f32 = 0.3;
const MAX_DETUNE: f32 = 1.0;

#[derive(Clone, Copy, Default, PartialEq)]
pub struct Key {
    pub channel: u8,
    pub note: u8,
    pub velocity: f32,
}

impl Key {
    pub fn is(&self, channel: u8, note: u8) -> bool {
        self.channel == channel && self.note == note
    }
}

/// Values from 0 to 1, by xorshift.
pub struct Rng(pub u32);

impl Rng {
    pub fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32
    }
}

pub struct Voice {
    /// Makes sound, though it may be fading out to make room for another one.
    pub on: bool,
    pub cut: bool,
    pub key: Key,
    pub held: bool,
    /// Notes played before this one.
    pub age: u64,
    pub pressure: f32,
    pub sources: Sources,
    /// In cycles.
    pub lfo_pos: [f64; LFOS],
    /// Since the start and since the last key.
    ms: f32,
    key_ms: f32,
    glide_from: f32,
    random: f32,
    fade: f32,
    envs: [Envelope; ENVS],
    /// Parameter values in the last block, if there was one.
    values: Option<[f32; dest::COUNT]>,
    /// In the last block too.
    increments: [[f32; MAX_UNISON]; OSCS],
    gain: Frame,
    phases: [[f32; MAX_UNISON]; OSCS],
    mod_phase: f32,
    rng: Rng,
    noise: [OnePoleLp; 2],
    filters: [Filter; 2],
    inserts: [Insert; 2],
    feedback: Frame,
}

fn pan(x: f32) -> Frame {
    let (sin, cos) = ((x + 1.0) * FRAC_PI_4).sin_cos();
    [cos * SQRT_2, sin * SQRT_2]
}

/// Where a mode reads the wave.
#[inline]
pub fn warp(mode: OscMode, intensity: f32, phase: f32) -> f32 {
    match mode {
        OscMode::Spectrum => phase,
        // Runs through the cycle quickly, then waits for the next one.
        OscMode::Formant => (phase * 8f32.powf(intensity)).min(1.0),
        OscMode::Bend => {
            let knee = 0.05 + 0.9 * intensity;
            if phase < knee { phase * 0.5 / knee } else { 0.5 + (phase - knee) * 0.5 / (1.0 - knee) }
        }
    }
}

/// How much faster than normal it reads there, at the most.
fn warp_speed(mode: OscMode, intensity: f32) -> f32 {
    match mode {
        OscMode::Spectrum => 1.0,
        OscMode::Formant => 8f32.powf(intensity),
        OscMode::Bend => 0.5 / (0.05 + 0.9 * intensity).min(0.95 - 0.9 * intensity),
    }
}

impl Voice {
    pub fn new(sr: f32) -> Self {
        Self {
            on: false,
            cut: false,
            key: Key::default(),
            held: false,
            age: 0,
            pressure: 0.0,
            sources: [0.0; _],
            lfo_pos: [0.0; LFOS],
            ms: 0.0,
            key_ms: 0.0,
            glide_from: 0.0,
            random: 0.0,
            fade: 0.0,
            envs: Default::default(),
            values: None,
            increments: Default::default(),
            gain: [0.0; 2],
            phases: Default::default(),
            mod_phase: 0.0,
            rng: Rng(1),
            noise: std::array::from_fn(|_| {
                let mut lp = OnePoleLp::default();
                lp.set_cutoff(sr, 800.0);
                lp
            }),
            filters: std::array::from_fn(|_| Filter::new(sr)),
            inserts: std::array::from_fn(|_| Insert::new(sr)),
            feedback: [0.0; 2],
        }
    }

    pub fn sounding(&self) -> bool {
        self.on && !self.cut
    }

    /// How loud it is, to find the one that is missed the least.
    pub fn level(&self) -> f32 {
        if self.on { self.fade * self.envs[ENVS - 1].level } else { 0.0 }
    }

    /// Starts a note. `restart` is for the phases of the oscillators.
    pub fn start(&mut self, key: Key, glide_from: f32, age: u64, pressure: f32, restart: bool) {
        self.rng = Rng((age as u32).wrapping_mul(0x9E37_79B9) | 1);
        // The first values are too similar.
        (0..8).for_each(|_| _ = self.rng.next());
        self.random = self.rng.next() * 2.0 - 1.0;
        for phase in self.phases.iter_mut().flatten() {
            *phase = if restart { 0.0 } else { self.rng.next() };
        }
        self.mod_phase = 0.0;
        self.on = true;
        self.cut = false;
        self.fade = 1.0;
        self.age = age;
        self.pressure = pressure;
        self.ms = 0.0;
        self.lfo_pos = [0.0; LFOS];
        self.values = None;
        self.gain = [0.0; 2];
        self.envs = Default::default();
        self.noise.iter_mut().for_each(OnePoleLp::reset);
        self.filters.iter_mut().for_each(Filter::reset);
        self.inserts.iter_mut().for_each(Insert::reset);
        self.feedback = [0.0; 2];
        self.glide_from = glide_from;
        self.press(key);
        self.trigger();
    }

    fn press(&mut self, key: Key) {
        self.key = key;
        self.key_ms = 0.0;
        self.held = true;
    }

    pub fn trigger(&mut self) {
        self.envs.iter_mut().for_each(Envelope::trigger);
    }

    /// Goes to another key without starting again.
    pub fn move_to(&mut self, key: Key, glide_ms: f32) {
        self.glide_from = self.pitch(glide_ms);
        self.press(key);
    }

    /// The note it is at, on its way from the last one.
    pub fn pitch(&self, glide_ms: f32) -> f32 {
        let note = self.key.note as f32;
        note + (self.glide_from - note) * (1.0 - self.key_ms / glide_ms.max(0.01)).max(0.0)
    }

    /// Adds a block to `out`. `shared` has the sources that all voices have in common
    /// and `lfo_pos` the LFOs that don't restart with the note.
    pub fn render(&mut self, cx: &Context, shared: &Sources, lfo_pos: &[f64; LFOS], out: &mut [Frame]) {
        let p = cx.p;
        let n = out.len();
        let ms = n as f32 / cx.sr * 1000.0;
        let old = self.values.unwrap_or(cx.plain);
        self.ms += ms;
        self.key_ms += ms;

        let sources = &mut self.sources;
        *sources = *shared;
        for (i, (env, p)) in self.envs.iter_mut().zip(&p.env).enumerate() {
            env.advance(p, ms, self.held || cx.pedal);
            sources[Source::Env1 as usize + i] = env.level;
        }
        for (i, lfo) in p.lfo.iter().enumerate() {
            let [rate, morph] = dest::group(&old, dest::LFO + 2 * i);
            if lfo.restart.value() {
                self.lfo_pos[i] += lfo.speed(rate, cx.tempo) * ms as f64 / 1000.0;
            } else {
                self.lfo_pos[i] = lfo_pos[i];
            }
            let fade = (self.ms / lfo.fade.value()).min(1.0);
            sources[Source::Lfo1 as usize + i] = lfo.at(self.lfo_pos[i], morph) * fade;
        }
        sources[Source::Velocity as usize] = self.key.velocity;
        sources[Source::Key as usize] = (self.key.note as f32 - 60.0) / 120.0;
        sources[Source::Pressure as usize] = self.pressure;
        sources[Source::Random as usize] = self.random;

        let new = cx.modulate(sources);
        // The first block has nothing to come from.
        let old = self.values.replace(new).unwrap_or(new);
        let ramp = |at: usize| Ramp::new(old[at], new[at], n);
        let silent = |at: usize| old[at] == 0.0 && new[at] == 0.0;

        // The inputs of the filters.
        let mut bus = [[[0.0f32; 2]; BLOCK]; 2];
        let pitch = self.pitch(p.voice.glide.value()) + cx.bend;
        let increment = |note: f32| util::f32_midi_note_to_freq(note) / cx.sr;

        // The modulation oscillator.
        let mut modulator = [0.0; BLOCK];
        let mod_increment = increment(pitch + new[dest::MOD_OSC]);
        if !silent(dest::MOD_OSC + 1) {
            let mut amount = ramp(dest::MOD_OSC + 1);
            for m in &mut modulator[..n] {
                self.mod_phase = (self.mod_phase + mod_increment).fract();
                *m = (TAU * self.mod_phase).sin() * amount.next();
            }
        }
        let mod_mode = p.mod_osc.mode.value();

        let unison = p.voice.unison.value() as usize;
        let [detune, spread] = dest::group(&new, dest::UNISON);
        for (i, osc) in p.osc.iter().enumerate() {
            let at = dest::OSC + 5 * i;
            if silent(at + 3) {
                continue;
            }
            let target = p.mod_osc.target.value();
            let modulated = target == ModOscTarget::All || target as usize == i + ModOscTarget::Osc1 as usize;
            let depth = |mode| if modulated && mod_mode == mode { 1.0 } else { 0.0 };
            let (ring, position_mod) = (depth(ModOscMode::Ring), depth(ModOscMode::Position));
            // Up to a cycle, with finer control near 0.
            let amount = new[dest::MOD_OSC + 1];
            let phase_mod = depth(ModOscMode::Phase) * amount;
            let mode = osc.mode.value();
            let table = &TABLES[osc.table.value() as usize];

            let mut sum = [[0.0f32; 2]; BLOCK];
            for u in 0..unison {
                let side = if unison > 1 { 2.0 * u as f32 / (unison - 1) as f32 - 1.0 } else { 0.0 };
                let to = increment(pitch + new[at] + side * detune * detune * MAX_DETUNE);
                let from = if self.ms > ms { self.increments[i][u] } else { to };
                let from = if from == 0.0 { to } else { from };
                self.increments[i][u] = to;

                // As many harmonics as fit below Nyquist, however it is warped.
                let speed = warp_speed(mode, old[at + 2]).max(warp_speed(mode, new[at + 2]));
                let fastest = from.max(to) * speed + phase_mod * amount * TAU * mod_increment;
                let alias_free = (2.0 * HARMONICS as f32 * fastest).log2().ceil();
                let last = (LEVELS - 1) as f32;

                // Neighbours in pitch go to opposite sides.
                let gains = pan(if u % 2 == 0 { side } else { -side } * spread);
                let (mut speed, mut position, mut intensity) =
                    (Ramp::new(from, to, n), ramp(at + 1), ramp(at + 2));
                let phase = &mut self.phases[i][u];
                for (sum, m) in sum[..n].iter_mut().zip(&modulator) {
                    *phase = (*phase + speed.next()).fract();
                    let intensity = intensity.next().clamp(0.0, 1.0);
                    let moved = *phase + phase_mod * m;
                    let read_at = warp(mode, intensity, moved - moved.floor());
                    let level = if mode == OscMode::Spectrum { last * (1.0 - intensity) } else { 0.0 };
                    let frame = (position.next() + position_mod * m).clamp(0.0, 1.0) * (FRAMES - 1) as f32;
                    let x = table.read(level.max(alias_free).min(last), frame, read_at);
                    sum[0] += x * gains[0];
                    sum[1] += x * gains[1];
                }
            }

            let scale = 1.0 / (unison as f32).sqrt();
            let (mut amp, mut route) = (ramp(at + 3), ramp(at + 4));
            for (s, m) in (0..n).zip(&modulator) {
                // Fully modulated, only the sidebands are left.
                let ringing = 1.0 + ring * (m - amount);
                let (amp, route) = (amp.next() * scale * ringing, route.next());
                for ch in 0..2 {
                    bus[0][s][ch] += sum[s][ch] * amp * (1.0 - route);
                    bus[1][s][ch] += sum[s][ch] * amp * route;
                }
            }
        }

        if !silent(dest::NOISE + 1) {
            let [color, _, route] = dest::group(&new, dest::NOISE);
            let (dark, bright) = ((1.0 - 2.0 * color).max(0.0), (2.0 * color - 1.0).max(0.0));
            let mut amp = ramp(dest::NOISE + 1);
            let [first, second] = &mut bus;
            for (a, b) in first[..n].iter_mut().zip(second) {
                let amp = amp.next();
                for (ch, lp) in self.noise.iter_mut().enumerate() {
                    let white = self.rng.next() * 2.0 - 1.0;
                    let x = white * (1.0 - dark) + lp.process(white) * (3.0 * dark - bright);
                    a[ch] += x * amp * (1.0 - route);
                    b[ch] += x * amp * route;
                }
            }
        }

        for (i, filter) in self.filters.iter_mut().enumerate() {
            let [cutoff, resonance, drive] = dest::group(&new, dest::FILTER + 3 * i);
            filter.set(p.filter[i].kind.value(), cutoff, resonance, drive, n);
        }
        let filter_fm = if mod_mode == ModOscMode::Filter { 0.95 } else { 0.0 };
        let (mut feedback, mut feedback_route) = (ramp(dest::FEEDBACK), ramp(dest::FEEDBACK + 1));
        let (mut series, mut mix) = (ramp(dest::ROUTING), ramp(dest::ROUTING + 1));
        let mut insert_ramps = [0, 1].map(|i| [ramp(dest::INSERT + 2 * i), ramp(dest::INSERT + 2 * i + 1)]);
        let insert_kinds = [0, 1].map(|i| (p.insert[i].kind.value(), p.insert[i].place.value()));
        // Saves half of the work when only the first filter is used.
        let second_heard = !silent(dest::ROUTING + 1);

        // The level.
        let done = self.envs[ENVS - 1].done();
        if self.cut {
            self.fade = (self.fade - ms / CUT_MS).max(0.0);
        }
        let sensitivity = p.amp_velocity.value();
        let [panning, level] = dest::group(&new, dest::AMP);
        let velocity = 1.0 - sensitivity * (1.0 - self.key.velocity);
        let level = level * self.envs[ENVS - 1].level * velocity * self.fade * GAIN;
        let gain = pan(panning).map(|x| x * level);
        let mut gains = [0, 1].map(|ch| Ramp::new(self.gain[ch], gain[ch], n));
        self.gain = gain;

        for (s, out) in out.iter_mut().enumerate() {
            let (feedback, feedback_route) = (feedback.next(), feedback_route.next());
            let (series, mix) = (series.next(), mix.next());
            let controls = insert_ramps.each_mut().map(|r| r.each_mut().map(Ramp::next));
            let inserts = &mut self.inserts;
            let mut insert = |at: InsertPlace, mut x: Frame| {
                for (i, insert) in inserts.iter_mut().enumerate() {
                    if insert_kinds[i].1 == at {
                        x = insert.process(insert_kinds[i].0, x, controls[i][0], controls[i][1]);
                    }
                }
                x
            };
            let returned = self.feedback.map(|x| x.tanh() * feedback);
            let input = |i: usize, share: f32| [0, 1].map(|ch| bus[i][s][ch] + returned[ch] * share);
            let fm = 1.0 + filter_fm * modulator[s];

            let a = self.filters[0].process(insert(InsertPlace::Filter1, input(0, 1.0 - feedback_route)), fm);
            let mut y = a;
            if second_heard {
                let b = input(1, feedback_route);
                let b = insert(InsertPlace::Filter2, [0, 1].map(|ch| b[ch] + a[ch] * series));
                let b = self.filters[1].process(b, fm);
                y = [0, 1].map(|ch| a[ch] + (b[ch] - a[ch]) * mix);
            }
            y = insert(InsertPlace::After, y);
            self.feedback = y;
            out[0] += y[0] * gains[0].next();
            out[1] += y[1] * gains[1].next();
        }
        self.on = !done && self.fade > 0.0;
    }
}
