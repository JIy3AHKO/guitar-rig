# pedanT

A set of guitar effect plugins, a sampler, a synthesizer and an electric piano, written
in Rust with [nih-plug](https://github.com/robbert-vdh/nih-plug). Each builds as **VST3** and
**CLAP** on macOS and Linux; chain them in your DAW in any order.

| Plugin            | Controls                                              | Notes |
|-------------------|-------------------------------------------------------|-------|
| pedanT Tuner      | Reference (430–450 Hz), Mute                          | YIN pitch detection on a decimated signal; note, octave, cents, Hz |
| pedanT Distortion | Drive, Tone, Level                                    | Tight HPF + mid hump, asymmetric anti-aliased (ADAA) tanh clipping |
| pedanT Fuzz       | Fuzz, Bass, Treble, Level                             | Super-Fuzz / FZ-2 style doom fuzz: subtle octave-up, two clipping stages, mid scoop |
| pedanT Amp        | Gain, Bass, Mid, Treble, Presence, Master, Cabinet    | Two preamp stages, tone stack, power-amp saturation, 4x12 cab sim |
| pedanT Delay      | Time (20–2000 ms), Feedback, Tone, Mix                | Filtered, softly saturated feedback; smoothed time gives tape-style bends |
| pedanT Reverb     | Size, Damping, Pre-delay, Mix                         | Freeverb-style (8 combs + 4 allpasses), band-limited wet signal |
| pedanT EQ         | 24 bands, Output, Gain scale, Delta, Bypass           | Stereo, zero-latency parametric EQ with a spectrum analyzer, see [below](#pedant-eq) |
| pedanT Multiband  | Per band: Threshold, Ratio, Gain, Attack, Release; two crossovers | Stereo three-band compressor that shows what it does to the spectrum, see [below](#pedant-multiband) |
| pedanT Sampler    | Mode, Start, Loop, End, Crossfade, Level, Root, Tune, Stretch, ADSR, Gain | Instrument: plays an audio file with MIDI notes, see [below](#pedant-sampler) |
| pedanT Synth      | 3 oscillators, 2 filters, inserts, 4 envelopes, 4 LFOs / step sequencers, 8 macros, 2 FX, EQ | Instrument: wavetable synthesizer in which nearly every knob can be modulated, see [below](#pedant-synth) |
| pedanT E-Piano    | Hammer, Tine, Offset, Distance, Decay, Tremolo, Gain  | Instrument: physical model of a Rhodes, see [below](#pedant-e-piano) |

The pedals also have an **On** switch, crossfaded so it doesn't click. All
parameters are host-automatable. Drag knobs vertically (Shift = fine), scroll to
nudge, double-click to reset.

The effects are mono: stereo inputs are averaged and the result is sent to both
channels. The tuner, the EQ, the multiband compressor, and any pedal that is
switched off keep the signal stereo.

## Presets

Every plugin has a **Presets** menu at the top: type a name to save the settings, or
click a preset to load it. *Default* resets the plugin. The switch that turns a
plugin off isn't part of a preset, and a sampler preset has the path of the audio
file, not the audio.

Presets are files, so you can rename, delete and share them in
`~/.local/share/pedanT/` (macOS: `~/Library/Application Support/pedanT/`).

The synth comes with 16: gliding hip-hop leads, basses, pads and 80s sounds. The
electric piano comes with [6](#pedant-e-piano). Saving under the name of one of them
replaces it; delete your file to get it back. They are in the `presets/` folder of the
plugin, listed in `src/factory.rs`.

## pedanT EQ

- **Shapes**: Bell, Low/High Shelf, Low/High Cut (6–96 dB/oct), Notch, Band Pass, Tilt Shelf
- **Magnitude-matched filters**: no "cramping" near Nyquist, still with zero latency
- **Stereo placement** per band: Stereo, Left, Right, Mid, Side
- **Analyzer**: pre/post/both (8192-point FFT, 4.5 dB/oct display tilt)
- **Delta** (listen to output − input), **band solo** (hold to audition),
  **gain scale** (0–200 % of all band gains)
- Resizable window (drag the bottom-right corner)

| Action on the graph       | Result |
|---------------------------|--------|
| Double-click empty space  | New band (low cut near the bottom end, high cut near the top, bell elsewhere) |
| Right-click empty space   | Add a band of a chosen shape |
| Drag a node               | Frequency + gain (cut/notch/band-pass: frequency + Q); Shift = fine |
| Scroll on a node          | Q |
| Click a node              | Open the band panel |
| Double-click / Delete key | Remove the band |
| Right-click a node        | Shape, slope, placement, bypass, delete |

The combined curve shows all bands together, even when some are on L/R/M/S only.

## pedanT Multiband

The graph shows the spectrum before (blue line) and after (white area), and the
gain applied right now at each frequency (cream curve). Drag the vertical lines
to move the crossovers and the nodes to set each band's gain; Shift = fine,
double-click to reset.

## pedanT Sampler

Put it on an instrument track and load a WAV, AIFF, FLAC, MP3 or OGG file of up
to 5 minutes. If it's a single note, the root key and tuning are detected.

- **One-shot** plays to the end, **Gate** while the key is held, **Loop** repeats
  the shaded part while the key is held
- Drag the markers on the waveform; Shift = fine, double-click to reset. The loop
  start snaps to where the wave matches the end, and **Crossfade** blends the seam
- Scroll on the waveform to zoom, drag it (or Shift-scroll) to move along,
  double-click to see it all
- **Detect root** sets the root key and tuning to the note between Start and End, for
  files with many samples
- **Level** keeps the loop as loud as it starts, so that a decaying note doesn't pulse.
  It's turned on when a single note is detected; turn it off for rhythms. If a very
  short loop still adds a tone of its own, raise **Crossfade**
- **Stretch** makes the sample last 25–400 % as long, at the same pitch
- 16 voices, velocity, pitch bend (±2 semitones), sustain pedal
- Band-limited resampling: high notes don't alias

The session stores the path of the file, not the audio, so keep the file in place.

## pedanT Synth

The three oscillators, the noise and the feedback each go to filter 1, filter 2 or
both (**F1–F2**). **Series** sends filter 1 on into filter 2, and the **F1–F2** knob
next to it sets which one is heard. FX 1, FX 2 and the EQ come after all voices.

- **Oscillators**: 8 wavetables, scanned with **Position**. **Intensity** depends on
  the mode: *Spectrum* takes harmonics away, *Formant* moves the formants up, *Bend*
  squeezes one half of the wave (50 % is neutral)
- **Mod Osc**: a sine that follows the keys, for ring, phase or position modulation
  of the oscillators, or FM of the filters
- **Filters**: low/highpass 12 and 24 dB, bandpass, notch, comb, and two saturated
  ones: Howl and Acid
- **Inserts**, per voice and before or after the filters: sine shaper, wavefolder,
  bitcrusher, sample & hold, frequency shifter, delay
- **FX**: chorus, flanger, phaser, delay, synced delay, reverb, tube
- **Voices**: 16, each with up to 8 oscillators in unison; poly, mono or legato, with glide
- Env 4 is always the envelope of the level as well

| To modulate               |        |
|---------------------------|--------|
| Drag a colored tab onto a knob | Connect it (up to 32 connections) |
| Drag the chip below the knob   | Amount; Shift = fine |
| Right-click the chip      | Scale it by another source (e.g. the wheel or the velocity), or remove it |
| **Matrix** tab            | All connections as a list |

**Key** at 100 % on a cutoff follows the keys exactly. An LFO can also be a sequence
of up to 16 steps: draw the levels, click a step's name to change its shape. Levels
snap to twelfths (Shift = free), so 12.5 % on a pitch gives semitones.

## pedanT E-Piano

No samples: each key has a tine that a hammer strikes and that swings past a magnetic
pickup. Modes, decay and pickup are fitted to recordings of a 1977 Rhodes Mark I
([jRhodes3d](https://github.com/sfzinstruments/jlearman.jRhodes3d)).

- **Hammer**: harder tips give a brighter attack
- **Tine**: the bell-like ting of the attack
- **Offset** of the tines from the middle of the pickups: at 0 % the octave is heard,
  higher up the note itself
- **Distance** to the pickups: closer barks more, like playing harder does
- All keys can sound at once; velocity, pitch bend (±2 semitones), sustain pedal, also
  half down

| Preset           |        |
|------------------|--------|
| Stage 73         | The plain piano |
| Suitcase 73      | Rounder, with the stereo tremolo of its built-in amp |
| Felt Tips 1970   | The soft hammers of the early ones: warm, hardly any ting |
| Dyno             | The bright, bell-like modification of the 80s |
| Hard Bark        | Pickups close to the tines, growls when played hard |
| Overtone Voicing | Tines in the middle of the pickups: the octave leads |

## Building

Requires a recent stable Rust toolchain.

```sh
cargo bundle-all                      # all plugins -> target/bundled/
cargo xtask bundle delay --release    # just one
cargo test --release
```

**Linux** additionally needs X11/OpenGL dev packages, e.g. on Debian/Ubuntu:
`sudo apt install libx11-xcb-dev libxcursor-dev libxcb-icccm4-dev libxcb-dri2-0-dev libgl-dev`.

### Installing

```sh
./install.sh          # build everything and install the VST3s to ~/.vst3
./install.sh <dir>    # ...or to another folder
```

On macOS pass `~/Library/Audio/Plug-Ins/VST3`. The CLAP versions stay in
`target/bundled/`; copy them to `~/.clap/` (macOS:
`~/Library/Audio/Plug-Ins/CLAP/`) if your DAW prefers those.

## Architecture

```
pedal/       Shared: the Effect trait, the Pedal<E> plugin wrapper (I/O, on/off,
             window), presets, knobs, frequency graph, spectrum analyzer, parameter constructors,
             filters, pitch detection, reverb, ADAA tanh
plugins/*/   One crate per plugin: its parameters, DSP and controls. The EQ
             and the instruments have their own windows, so they don't use Pedal<E>
```

The audio thread never locks or allocates; buffers are allocated in `prepare()`.
Debug builds enforce this via `assert_process_allocs`.

To add a plugin, copy a crate in `plugins/`, give it new `CLAP_ID` and `VST3_ID`
values, and add it to `bundler.toml` and the `bundle-all` alias in
`.cargo/config.toml`.

## License

nih-plug's VST3 bindings are GPLv3, so a distributed VST3 build of these plugins
must be GPLv3 too. The CLAP builds alone have no such requirement.
