//! An audio file, prepared for being played at any pitch.

use pedal::pitch::{detect_pitch, FRAME_LEN};
use std::error::Error;
use std::f32::consts::PI;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::TrackType;
use symphonia::core::io::MediaSourceStream;

pub const EXTENSIONS: [&str; 6] = ["wav", "aif", "aiff", "flac", "mp3", "ogg"];
/// How many frames share one entry in `peaks`.
const PEAK_FRAMES: usize = 256;
const MAX_SECONDS: usize = 300;
/// The level is measured this often, over a window of `LEVEL_WINDOW` steps.
const LEVEL_STEP_SECONDS: f32 = 0.005;
const LEVEL_WINDOW: usize = 10;

/// The interpolation kernel is a windowed sinc with this many zero crossings on
/// each side, tabulated at `PHASES` points between them.
const ZERO_CROSSINGS: usize = 8;
const PHASES: usize = 512;
const KERNEL_LEN: usize = ZERO_CROSSINGS * PHASES + 2;

static KERNEL: LazyLock<[f32; KERNEL_LEN]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let x = PI * i as f32 / PHASES as f32;
        let w = x / ZERO_CROSSINGS as f32;
        match i {
            0 => 1.0,
            _ if i >= ZERO_CROSSINGS * PHASES => 0.0,
            // Blackman window
            _ => x.sin() / x * (0.42 + 0.5 * w.cos() + 0.08 * (2.0 * w).cos()),
        }
    })
});

/// Left and right.
pub type Frame = [f32; 2];

#[derive(Default)]
pub struct Sample {
    pub path: PathBuf,
    pub sr: f32,
    /// The audio, followed by copies at 1/2, 1/4, ... of the sample rate: they
    /// keep playing much faster than recorded cheap.
    octaves: Vec<Vec<Frame>>,
    /// The detected pitch as a fractional MIDI note.
    pub note: Option<f32>,
    /// The level as the sample goes on.
    levels: Vec<f32>,
    /// The lowest and highest value in each `PEAK_FRAMES`, to draw long parts fast.
    peaks: Vec<[f32; 2]>,
}

impl Sample {
    pub fn load(path: &Path) -> Result<Self, String> {
        let (audio, sr) = decode(path).map_err(|e| format!("{e}: {}", path.display()))?;
        Ok(Self { path: path.to_owned(), ..Self::new(audio, sr) })
    }

    pub fn new(audio: Vec<Frame>, sr: f32) -> Self {
        let peaks = audio.chunks(PEAK_FRAMES).map(extremes).collect();
        let levels = measure_levels(&audio, sr);
        let mut octaves = vec![audio];
        while let Some(last) = octaves.last().filter(|last| last.len() > 2 * ZERO_CROSSINGS) {
            octaves.push((0..last.len() / 2).map(|i| interpolate(last, 2.0 * i as f64, 2.0)).collect());
        }
        let mut sample = Self { sr, octaves, peaks, levels, ..Self::default() };
        sample.note = sample.detect_note(0.0, 1.0);
        sample
    }

    /// Length in frames.
    pub fn len(&self) -> usize {
        self.octaves.first().map_or(0, Vec::len)
    }

    /// The lowest and highest value between two positions in frames, or 0.
    pub fn extremes(&self, from: f64, to: f64) -> [f32; 2] {
        let (items, size) =
            if to - from < PEAK_FRAMES as f64 { (&self.octaves[0], 1.0) } else { (&self.peaks, PEAK_FRAMES as f64) };
        let first = ((from / size) as usize).min(items.len() - 1);
        extremes(&items[first..((to / size) as usize).clamp(first + 1, items.len())])
    }

    /// The audio at `pos` (in frames) when played `speed` times as fast as
    /// recorded, without the frequencies that would alias.
    pub fn read(&self, pos: f64, speed: f32) -> Frame {
        let octave = (speed.max(1.0).log2() as usize).min(self.octaves.len() - 1);
        let scale = (1 << octave) as f32;
        interpolate(&self.octaves[octave], pos / scale as f64, speed / scale)
    }

    /// The level around `pos`, regardless of what comes after `end`.
    pub fn level(&self, pos: f64, end: f64) -> f32 {
        let step = (LEVEL_STEP_SECONDS * self.sr) as f64;
        let level = |pos: f64| {
            let last = self.levels.len() - 1;
            let x = (pos / step).clamp(0.0, last as f64);
            let (a, b) = (self.levels[x as usize], self.levels[(x as usize + 1).min(last)]);
            a + (b - a) * x.fract() as f32
        };
        // Closer to the end than this, it's assumed to go on changing as it did.
        let measurable = end - step * LEVEL_WINDOW as f64 / 2.0;
        if pos > measurable {
            level(measurable).powi(2) / level(2.0 * measurable - pos)
        } else {
            level(pos)
        }
    }

    /// The loop start near `start` where the audio best continues what comes
    /// before `end`, so that the loop neither clicks nor beats. Positions are
    /// fractions of the sample.
    pub fn snap_loop_start(&self, start: f32, end: f32) -> f32 {
        let Some(audio) = self.octaves.first() else { return start };
        let window = (0.02 * self.sr) as usize;
        let to_frame = |x: f32| (x as f64 * audio.len() as f64).round() as usize;
        // What comes before the loop start is compared, so there must be some.
        let (start_frame, end_frame) = (to_frame(start).max(window), to_frame(end));
        if start_frame >= end_frame {
            return start;
        }
        // Stays away from the end: a loop of no length would match perfectly.
        let reach = window.min((end_frame - start_frame) / 2);
        let before_end = &audio[end_frame - window..end_frame];
        ((start_frame - reach).max(window)..=start_frame + reach)
            .map(|frame| (similarity(&audio[frame - window..frame], before_end), frame))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(start, |(_, frame)| (frame as f64 / audio.len() as f64) as f32)
    }

    /// The pitch between two fractions of the sample, if that's mostly a single note.
    pub fn detect_note(&self, start: f32, end: f32) -> Option<f32> {
        // The detector's range is right at about 24 kHz.
        let octave = (self.sr / 24_000.0).log2().round().max(0.0) as usize;
        let audio = self.octaves.get(octave)?;
        let to_frame = |x: f32| (x as f64 * audio.len() as f64) as usize;
        let audio = audio.get(to_frame(start)..to_frame(end))?;
        let rate = self.sr / (1 << octave) as f32;
        let last = audio.len().checked_sub(FRAME_LEN)?;

        let mut diff = [0.0; FRAME_LEN];
        let mut notes: Vec<f32> = (0..=last)
            .step_by((last / 50).max(FRAME_LEN / 4))
            .filter_map(|start| {
                let frame: Vec<f32> = audio[start..start + FRAME_LEN].iter().map(|f| (f[0] + f[1]) / 2.0).collect();
                detect_pitch(&frame, &mut diff, rate, 25.0, 2500.0)
            })
            .map(|freq| 69.0 + 12.0 * (freq / 440.0).log2())
            .collect();
        notes.sort_by(f32::total_cmp);
        let median = *notes.get(notes.len() / 2)?;
        let agreeing = notes.iter().filter(|&note| (note - median).abs() < 0.5).count();
        (agreeing * 2 > notes.len()).then_some(median)
    }
}

fn extremes(audio: &[Frame]) -> [f32; 2] {
    audio.iter().flatten().fold([0.0; 2], |[low, high], &x| [low.min(x), high.max(x)])
}

/// 1 if one is a louder copy of the other, 0 if they have nothing in common.
pub fn similarity(a: &[Frame], b: &[Frame]) -> f32 {
    // Summed in lanes, which the compiler turns into SIMD: this is most of the work of stretching.
    const LANES: usize = 8;
    let (mut product, mut energy_a, mut energy_b) = ([0.0; LANES], [0.0; LANES], [0.0; LANES]);
    for (a, b) in a.as_flattened().chunks_exact(LANES).zip(b.as_flattened().chunks_exact(LANES)) {
        for i in 0..LANES {
            product[i] += a[i] * b[i];
            energy_a[i] += a[i] * a[i];
            energy_b[i] += b[i] * b[i];
        }
    }
    let sum = |lanes: [f32; LANES]| lanes.iter().sum::<f32>();
    sum(product) / (sum(energy_a) * sum(energy_b) + 1.0e-18).sqrt()
}

/// Reads between the frames of `audio`, low-passed to suit `speed`.
fn interpolate(audio: &[Frame], pos: f64, speed: f32) -> Frame {
    if speed <= 1.0 && pos >= 0.0 && pos.fract() == 0.0 {
        // The kernel is 0 at all other frames.
        return audio.get(pos as usize).copied().unwrap_or_default();
    }
    let step = 1.0 / speed.max(1.0);
    let reach = (ZERO_CROSSINGS as f32 / step) as f64;
    let first = (pos - reach).ceil().max(0.0) as usize;
    let last = (pos + reach) as usize;
    let mut out = [0.0; 2];
    for (i, frame) in audio.iter().enumerate().take(last + 1).skip(first) {
        let x = (i as f64 - pos).abs() as f32 * step * PHASES as f32;
        let k = (x as usize).min(KERNEL_LEN - 2);
        let weight = KERNEL[k] + (KERNEL[k + 1] - KERNEL[k]) * (x - k as f32);
        out[0] += frame[0] * weight;
        out[1] += frame[1] * weight;
    }
    out.map(|x| x * step)
}

fn decode(path: &Path) -> Result<(Vec<Frame>, f32), Box<dyn Error>> {
    let stream = MediaSourceStream::new(Box::new(File::open(path)?), Default::default());
    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(extension);
    }
    let mut format =
        symphonia::default::get_probe().probe(&hint, stream, Default::default(), Default::default())?;
    let track = format.default_track(TrackType::Audio).ok_or("no audio in it")?;
    let track_id = track.id;
    let codec = track.codec_params.as_ref().and_then(|c| c.audio()).ok_or("unknown codec")?;
    let mut decoder = symphonia::default::get_codecs().make_audio_decoder(codec, &Default::default())?;

    let mut audio: Vec<Frame> = Vec::new();
    let mut sr = 0;
    let mut samples: Vec<f32> = Vec::new();
    // A damaged file gives whatever can be read of it.
    while let Ok(Some(packet)) = format.next_packet() {
        if packet.track_id != track_id {
            continue;
        }
        let Ok(buffer) = decoder.decode(&packet) else { continue };
        sr = buffer.spec().rate();
        buffer.copy_to_vec_interleaved(&mut samples);
        samples.iter_mut().filter(|x| !x.is_finite()).for_each(|x| *x = 0.0);
        let channels = buffer.num_planes().max(1);
        audio.extend(samples.chunks_exact(channels).map(|c| [c[0], c[1.min(channels - 1)]]));
        if audio.len() > MAX_SECONDS * sr as usize {
            return Err(format!("longer than {} minutes", MAX_SECONDS / 60).into());
        }
    }
    if audio.is_empty() {
        return Err("no audio in it".into());
    }
    Ok((audio, sr as f32))
}

/// RMS, never quite 0, over Hann windows centred on each step.
fn measure_levels(audio: &[Frame], sr: f32) -> Vec<f32> {
    let step = LEVEL_STEP_SECONDS * sr;
    let reach = (step * LEVEL_WINDOW as f32 / 2.0) as usize;
    let window: Vec<f32> = (0..2 * reach).map(|i| 1.0 - (PI * i as f32 / reach as f32).cos()).collect();
    (0..=(audio.len() as f32 / step) as usize)
        .map(|i| {
            let center = (i as f32 * step) as usize;
            let first = center.saturating_sub(reach);
            let (mut energy, mut total) = (0.0, 0.0);
            for (frame, weight) in audio[first..].iter().zip(&window[first + reach - center..]) {
                energy += weight * (frame[0] * frame[0] + frame[1] * frame[1]);
                total += weight;
            }
            (energy / total.max(1.0e-6)).sqrt().max(1.0e-6)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    fn tone(freq: f32, seconds: f32) -> Vec<Frame> {
        (0..(seconds * SR) as usize)
            .map(|i| {
                let w = std::f64::consts::TAU * freq as f64 * i as f64 / SR as f64;
                [(0.4 * w.sin() + 0.2 * (2.0 * w).sin()) as f32; 2]
            })
            .collect()
    }

    fn rms(audio: impl Iterator<Item = f32>) -> f32 {
        let (sum, n) = audio.fold((0.0, 0), |(sum, n), x| (sum + x * x, n + 1));
        (sum / n as f32).sqrt()
    }

    #[test]
    fn detects_the_note() {
        for note in [28.0, 40.0, 60.3, 69.0, 95.8] {
            let freq = 440.0 * 2f32.powf((note - 69.0) / 12.0);
            let detected = Sample::new(tone(freq, 1.0), SR).note.unwrap();
            assert!((detected - note).abs() < 0.05, "{note} detected as {detected}");
        }
    }

    #[test]
    fn detects_the_note_of_a_region() {
        let audio = [220.0, 330.0, 440.0].map(|freq| tone(freq, 1.0)).concat();
        let sample = Sample::new(audio, SR);
        assert_eq!(sample.note, None);
        for (start, end, note) in [(0.0, 0.33, 57.0), (0.34, 0.66, 64.02), (0.67, 1.0, 69.0)] {
            assert!((sample.detect_note(start, end).unwrap() - note).abs() < 0.05);
        }
        for (start, end) in [(0.5, 0.5), (0.5, 0.501), (0.9, 0.1)] {
            assert_eq!(sample.detect_note(start, end), None);
        }
    }

    #[test]
    fn extremes_of_long_and_short_parts() {
        let mut audio = vec![[0.0; 2]; 10_000];
        audio[5000] = [0.5, -0.25];
        let sample = Sample::new(audio, SR);
        for (from, to, expected) in [
            (0.0, 10_000.0, [-0.25, 0.5]),
            (0.0, 4000.0, [0.0; 2]),
            (5000.0, 5001.0, [-0.25, 0.5]),
            (5000.2, 5000.4, [-0.25, 0.5]),
            (5001.0, 5002.0, [0.0; 2]),
            (10_000.0, 10_000.0, [0.0; 2]),
        ] {
            assert_eq!(sample.extremes(from, to), expected, "{from}..{to}");
        }
    }

    #[test]
    fn noise_and_short_samples_have_no_note() {
        let mut seed = 1u32;
        let noise = std::iter::repeat_with(|| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            [(seed >> 9) as f32 / (1u32 << 23) as f32 - 0.5; 2]
        });
        assert_eq!(Sample::new(noise.take(48_000).collect(), SR).note, None);
        for len in [1, 10, 1000] {
            assert_eq!(Sample::new(vec![[0.5; 2]; len], SR).note, None);
        }
    }

    #[test]
    fn unchanged_at_the_original_speed() {
        let audio = tone(440.0, 0.1);
        let sample = Sample::new(audio.clone(), SR);
        for (i, frame) in audio.iter().enumerate() {
            assert!((sample.read(i as f64, 1.0)[0] - frame[0]).abs() < 1.0e-6);
        }
    }

    #[test]
    fn plays_fast_without_aliasing() {
        // At these speeds the tone is far above what 48 kHz can hold.
        for (freq, speed) in [(18_000.0, 2.0), (18_000.0, 1.9), (9000.0, 5.0), (2000.0, 24.0)] {
            let audio: Vec<Frame> =
                (0..96_000).map(|i| [(2.0 * PI * ((freq * i as f32 / SR) % 1.0)).sin(); 2]).collect();
            let sample = Sample::new(audio, SR);
            let out = rms((200..3000).map(|i| sample.read(i as f64 * speed as f64, speed)[0]));
            assert!(out < 0.003, "{freq} Hz at {speed}x: {out}");
        }
        // And one that fits keeps its level.
        let sample = Sample::new(tone(440.0, 2.0), SR);
        let out = rms((200..3000).map(|i| sample.read(i as f64 * 5.0, 5.0)[0]));
        assert!((out / rms(tone(440.0, 1.0).iter().map(|f| f[0])) - 1.0).abs() < 0.02);
    }

    #[test]
    fn loop_start_snaps_to_the_phase_at_the_end() {
        let sample = Sample::new(tone(100.0, 1.0), SR);
        let period = 480.0;
        for (start, end) in [(0.5, 0.9031), (0.123, 1.0), (0.0, 0.5), (0.49, 0.5)] {
            let snapped = sample.snap_loop_start(start, end);
            let periods = (end - snapped) * SR / period;
            assert!((periods - periods.round()).abs() < 0.01 && periods > 0.5, "{start}..{end}: {periods} periods");
            assert!((snapped - start).abs() < 0.0401);
        }
    }

    #[test]
    fn missing_file_is_an_error() {
        assert!(Sample::load(Path::new("/no/such/file.wav")).is_err());
    }
}
