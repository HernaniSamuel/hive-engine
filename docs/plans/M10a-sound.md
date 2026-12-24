# Plan: M10a Sound

Status: Approved
ADRs: 0027, 0028 (build on 0003, 0004, 0012, 0013, 0016, 0017, 0022)
Implementer model: sonnet
Base: 9a56f37
Goal: positional sound that follows the camera, on desktop and web: footsteps, blocks broken and placed, muffled behind blocks, with reverb from the surroundings.

You hear (`cargo run -p sandbox`, and in a browser after the first click):
- Steps as you walk, quicker when you run, different on stone, dirt, brick and grass;
  a louder one when you land from a height.
- A block breaking or being placed, from where it is: turn, and it moves around you.
- T makes the targeted block tick once a second, until T again: walk around it to hear
  direction and distance, and put a wall between to hear it go dull.
- Dig into a hill: your steps start to echo, and stop when you come out.
- The panel's new group `audio`: `volume`, `reverb`, `occlusion`.

No picture changes except `panel` and `streaming`, by the new group and metrics.

Done when:
- The gate passes; the reference images are unchanged.
- Tests that render the mixer and measure it: a sound on the right is louder on the
  right; twice as far is half as loud, within 5 %; a muffled one loses more at
  5 kHz than at 200 Hz; the reverb's decay is the time asked, within 20 %: an impulse
  into the network, its whole band, and the time at which Schroeder's backward integral
  of the output's energy crosses -60 dB. (Simulated for the review: 0.29, 0.86 and 2.56 s
  for 0.3, 1 and 3; the low-pass in the loop makes it a little short.)
- `cargo bench -p hive-audio`: `mix/64_voices`, 480 samples (10 ms) at 48 kHz with
  reverb, under 1 ms on the development machine.
- Manual, by the owner, on desktop and in a browser: everything under "You hear"; no
  clicks or gaps while walking; sound survives switching the output device (desktop),
  minimizing and restoring; `audio` on the panel has a mean under 0.2 ms walking on the
  terrain, desktop, release build; a machine or browser with no sound output runs.

Out of scope:
- Microphone, its echo and its loudness for the game: M10b.
- Sounds that loop, stop or move, music and ambience: no milestone yet (ADR 0027).
- Compressed formats, hot reload of sounds: when a game has sounds that need them.
- How much each block absorbs sound; sound bending around corners; delay between the
  ears, Doppler: no milestone yet.
- Mixing off the main thread on the web: only if glitches are heard (ADR 0028).

Defaults taken without asking:
- 64 sounds at once; one more is not played. Heard up to 48 m.
- Volume 100 %, reverb and occlusion on. The volume is not saved (settings are not).
- T for the beacon, a test tool of the sandbox that the roadmap does not name.
- Sound pauses with the simulation, when the window is minimized or hidden.
- Benchmarks and screenshots open no sound output.
- `hound` reads the WAV files: no dependencies, and it handles their many headers.

## Design

**`hive-assets`, `sound.rs`.** `SoundClip { samples: Arc<[f32]>, rate: u32 }` with
`from_wav(&[u8]) -> Result<SoundClip, SoundError>`: PCM, 16 bits, one channel, 8000 to
96 000 Hz, at least one sample; samples are divided by 32 768.

**`hive`, Game API** (headless too), `sound.rs`:

```rust
pub struct SoundDef { pub name: String, pub wav: Vec<u8> }
pub struct SoundId(u16);                    // declaration order, at most 1024
pub struct SoundPlay {
    pub sound: SoundId,
    pub position: Vec3,
    pub volume: f32,                        // clamped to 0..=4; scales the file
    pub pitch: f32,                         // clamped to 0.25..=4; 2 is an octave up
}
pub enum PlayError { UnknownSound(SoundId), NotFinite }
impl Setup { pub fn sound(&mut self, def: &SoundDef) -> Result<SoundId, SetupError>; }
impl World { pub fn play_sound(&mut self, play: &SoundPlay) -> Result<(), PlayError>; }
```

`SetupError` gains `TooManySounds`; the other errors are those of textures. `World`
keeps at most 256 requests; a further one is dropped and `play_sound` still returns `Ok`.
`Runner::take_sounds(&mut self, out: &mut Vec<SoundPlay>)`, public and in every build,
appends them to `out` and forgets them, for the client, tests of games (the sandbox's) and later a server; a game
has no way to read them in `tick`. Unlike the moves, a tick does not
clear them, since a frame can run several ticks. `RunError` gains
`Sound { name, error }`, found before the window opens; `screenshot` does not decode
sounds. `hive::sound!(name, path)` is `texture!` without the path.

**`hive-audio`** (layer 2; depends on `hive-assets`, `hive-diagnostics`, glam).
`channel(rate: u32) -> (Voices, Mixer)`: `Voices` stays on the main thread, `Mixer`
goes to the device. They share, in an `Arc`:
- 64 slots of atomics: `busy`, and the targets `left`, `right`, `cutoff` and `send`,
  `f32` as bits. `Voices` claims a slot that is not busy, stores its targets, sets
  `busy` (release), then queues the start; the mixer clears it when the sound ends.
- the targets of the master volume and of the reverb's wet level and decay time.

A start (slot, `SoundClip`, samples to advance per output sample) goes through a
`std::sync::mpsc::sync_channel` of 64, sent with `try_send`; if that fails the slot is
freed. The clips also live in the app's list, which outlives the mixer's copies, so the
mixer never frees one. Relaxed atomics are enough for the targets: one read half
updated lasts one block, and the ramp hides it.

*`Voices`* (main thread):
- `play(&SoundClip, position, volume, pitch, &Hearing, &AudioSettings, occluded)` ignores a
  sound beyond 48 m. It computes the targets, occlusion included, before it queues the
  start, so a sound behind a wall is dull from its first sample.
- `update(&Hearing, &AudioSettings, RoomSound, occluded)`, once a frame, stores new targets
  for every busy slot, the volume and the reverb (wet 0 with `reverb` off).
- `Hearing` is the camera's position and rotation, `RoomSound` the wet level and decay time
  `Room` gives, and `occluded` an `impl FnMut(Vec3) -> bool`.

With `v` the source in the camera's axes and `d` its distance:
- gain `g = volume * max(0, 1 - (d / 48)²) / max(d, 1)`;
- pan `p = v.x / max(d, 1)`, `left = g cos((p + 1) π/4)`, `right = g sin((p + 1) π/4)`;
- `send = g`, which occlusion leaves alone: the room still carries the sound;
- occluded: `left` and `right` × 0.4 and `cutoff` 800 Hz; else `cutoff` 20 kHz.

"Twice as far is half as loud" is tested from 1 to 2 m, where the first factor
matters by 0.13 %.

*`Room`* (main thread) keeps the distance hit, or none, of 32 directions spread evenly
over the sphere (a Fibonacci lattice). `probe(cast: impl FnMut(Vec3) -> Option<f32>)`
refreshes the next 4, once a frame. With `f` the fraction that hit within 32 m and `m`
their mean distance: wet `0.5 * clamp((f - 0.55) / 0.4, 0, 1)`, decay time `clamp(0.2 *
m, 0.3, 3.0)` seconds. In the open the ground alone gives `f` near 0.5, so nothing is
heard. With no hit at all (open sky, chunks not loaded, directions not cast yet) wet is
0 and the decay time 0.3, never 0/0. `m` stands for the volume over the surface of
Sabine's formula. The constants are starting points the owner tunes by ear.

*`Mixer::render(&mut self, out: &mut [f32], channels: usize)`* fills interleaved
samples. Per voice: linear interpolation at an `f64` position; a one-pole low-pass (`a =
1 - exp(-2π cutoff / rate)`). Gains, cutoffs and the volume approach their targets with
a time constant of 10 ms (a new voice starts at them), the wet level and the gains of
the reverb's lines with one of 100 ms, so nothing jumps. The reverb is a feedback delay
network: 8 lines of 1031, 1327, 1523, 1801, 2053, 2311, 2617 and 2903 samples at 48 kHz,
scaled to the rate; feedback `x_i - (2/8) Σx`; each line with gain `10^(-3 length /
(decay * rate))` and a 5 kHz low-pass. Its input is the sum of each voice's sample ×
`send`, taken before the voice's low-pass, and enters every line × `1/√8`. Each side
adds wet × 0.5 × the sum of its lines, even ones left and odd ones right, to the dry
sound, before the volume. Values under 1e-15 become 0 (denormals are slow), and a silent
network is skipped; one that starts from silence takes the wet level and line gains at
their targets, with no ramp. The sum times the volume passes unchanged up to 0.8 and bends
smoothly towards 1 above it (`0.8 + 0.2 tanh((x - 0.8) / 0.2)`). One channel gets the
mean of the two; channels past the second get silence. `render` neither allocates, locks
nor panics.

*`AudioSettings`* (group `audio`): `volume`, a choice of off, 25, 50, 75 and 100 %;
`reverb` and `occlusion`, toggles. Metrics: `audio`, the frame's time for all of this on
the main thread; `audio.mix`, the longest `render` since the last frame; the gauge
`audio.voices`.

**`hive-platform`, `audio.rs`** (feature `audio`).

```rust
impl AudioOutput {
    /// Opens the default device; `make` gets its sample rate and gives what fills
    /// a buffer of interleaved samples, for a number of channels.
    pub fn open<F>(make: impl FnOnce(u32) -> F) -> Result<Self, AudioError>
    where F: FnMut(&mut [f32], usize) + Send + 'static;
    pub fn set_playing(&self, playing: bool);
    pub fn is_lost(&self) -> bool;          // the device went away: open again
    pub fn take_longest_fill(&self) -> Duration;
}
```

It takes the device's default configuration if that is `f32`, else the first `f32` or
`i16` one, converting through a buffer that grows only at the first call. cpal's
`DeviceNotAvailable` and `StreamInvalidated` set the lost flag (on Windows a change of
the default device arrives so); its other errors are logged once each. On the web
`set_playing(true)` also resumes a context the browser suspended.

**`hive`, `client/audio.rs`.** Owns the clips, the output, `Voices` and `Room`.
- Opens when the renderer is ready (opening took 32 ms on the development machine); on
  the web (`IS_WEB`) at the first key or mouse press instead, and each later press
  calls `set_playing(true)` again while the window is awake.
- Failing to open is logged once and the game runs in silence. A lost output is opened
  again, with a new mixer, at most once a second and 5 times in a row, then given up
  with a log line; the count starts again once an output has lasted 10 s. Sounds under
  way are lost.
- Each frame, after `present`: probe the room, take the requests and start them, update
  the voices. Requests are taken and discarded while there is no output.
- `occluded`: rays go from the camera to the source and to the centres of the faces of the
  source's cell that are turned to the camera (at most 3); the source is muffled if every
  one is blocked. One is blocked when, with a reach 0.05 short of its point, it hits a
  block other than the source's own. The faces keep a block broken in view clear: the ray
  to the middle of its hole often crosses the block beside it. The 0.05 does the same for
  the ground under a footstep. A camera inside a block hears everything muffled, on purpose.
- Plays while the loop is neither asleep nor hidden.

**Sandbox.** `scripts/make-sounds.mjs` (Node, which the gate needs already) writes
`examples/sandbox/assets/sounds/`: per material two steps (0.2 s) and a break (0.35 s),
12 files at 44.1 kHz, at most 31 KB each, from filtered noise and short decaying tones
with a fixed seed, so running it again gives the same bytes. `.gitattributes` marks
`*.wav` binary. `sounds.rs`:
- *Steps*: walking on the ground adds the horizontal distance moved; at 2.2 m it
  subtracts 2.2, so nothing is lost at any tick rate, and plays a step of the block
  under the feet (the one under the middle, else the first that is not air under the
  box), at the feet, volume 0.5. The two files alternate and the pitch varies within ±10
  % by a counter kept in the state, not by a clock.
- *Landing*: touching the ground `h` below the highest point since leaving it plays a
  step and starts the distance again, if `h` is at least 0.5 m: at volume 0.5 below 2 m
  (a jump on flat ground is 1.25), and `min(0.4 + h / 10, 1)` from there. Heights,
  unlike the last tick's speed, do not depend on the tick rate. Standing still, flying
  and a playing flight make no steps.
- *Break* plays the broken block's sound at its centre; *place* the placed block's, at
  pitch 1.4.
- *Beacon*: T (`sandbox:beacon`) puts it at the targeted block, or takes it away if
  there is one. At once, and then every second, it plays the break sound of the block
  there now, at its centre and volume 1; it goes when a loaded chunk has air there
  (broken, or the terrain changed), and is silent while its chunk is not
  loaded (`World::is_loaded`, which games have since M7). Only
  one at a time. Without it nothing in the sandbox would be heard from behind a wall: a
  player breaks only what is in view.

Web: the same code; `cpal` with its feature `wasm-bindgen`.

Dependencies:
- `cpal` 0.18.2, feature `wasm-bindgen`, used by `hive-platform` (feature `audio`): the
  sound device, native and web (built for `wasm32-unknown-unknown` while planning).
- `hound` 3.5.1, used by `hive-assets`: reads WAV; pure Rust, no dependencies.

## 1. feat(assets): decode sounds
- Status: done
- Changes: `hive-assets` (`sound.rs`, crate docs), `Cargo.toml`; ARCHITECTURE.md, crate map.
- Tests: samples and rate come back from a WAV written in the test; stereo, 8 and 24 bits,
  float, an empty file, a cut one and rates out of range are refused, each with its error.
- Decisions:
  - `SoundError` is in `sound.rs`, not in `error.rs`, which is the textures': the plan names
    one file for sounds.
  - `SoundClip`'s fields are private, read through `samples()` and `rate()`, so that the
    mixer can rely on at least one sample and a rate in range.
  - `SoundClip::from_pcm16(&[i16], rate)`, added beside `from_wav` as `from_rgba8` is beside
    `from_png`: later steps' tests need clips without a WAV file. It takes `i16`, so every
    sample is finite and in range with no further error.
  - `MIN_RATE` and `MAX_RATE` are public constants (the plan's 8000 and 96 000 Hz).
  - Errors: `Channels(n)`, `Float`, `Bits(n)`, `Rate(hz)`, `Empty` and `Decode(message)`.
    The header is judged first (channels, float, bits), then the samples are read, then
    rate and length. An empty file (no bytes) is `Decode`; a WAV with no sample is `Empty`.
    Encodings hound does not know (ADPCM and others) are `Decode` with its message.
  - The samples are collected with no capacity from the header's data length, so a false
    one cannot reserve gigabytes; a test checks that such a file is refused.

## 2. feat(hive): let games declare and play sounds
- Status: done
- Changes: `hive` (`sound.rs`, `setup.rs`, `world.rs`, `simulation.rs`, `runner.rs`,
  `lib.rs`); ARCHITECTURE.md, "Simulation and presentation".
- Tests: ids in order; every setup error; unknown and not finite requests are refused;
  volume and pitch are clamped; requests of several ticks are taken once, in order; the
  257th is dropped; it builds without `client`, and `headless` passes.
- Decisions:
  - `RunError::Sound` and the re-export of `SoundError` are left to step 6, which decodes the
    files and lists `client.rs` and the test of a broken WAV. Until then the client neither
    decodes sounds nor takes requests, which stop at 256.
  - `sound.rs` also holds the waiting requests (`SoundRequests`, `pub(crate)`), with the
    checks, the clamps and the cap, so `World` only delegates and the rules are tested
    where they are.
  - `Setup` keeps the sounds and checks their names itself, with `hive_world::is_valid_name`
    and a `hive:` prefix test: the registry of `hive-world` is for what the world stores.
    The order of the checks is that of textures.
  - `World::new` keeps its signature; the simulation adds the number of declared sounds
    with `with_sounds`, so that the existing callers, none of which has sounds, are not touched.
  - `NotFinite` covers the volume and the pitch too, not only the position: an infinite one
    is refused, not clamped. An unknown id is reported before a number that is not finite.
  - A request is checked before the cap, so a full list still returns errors.
  - `SoundId::index()` and `Simulation::sounds()` are public, as `TextureId::index` and
    `textures()` are: the sandbox's tests of step 7 need to tell sounds apart and decode
    every file.
  - `SetupError::DuplicateName` and `ReservedNamespace` now say that sounds are a kind of
    content too; `game.rs`, not in the step's list, names them in `init`'s docs.

## 3. feat(audio): mix sounds
- Status: done
- Changes: `hive-audio`, new (`voices.rs`, `mixer.rs`, crate docs, benchmark), without the
  reverb: `RoomSound` is defined here and `update` stores it, unused until step 4; ARCHITECTURE.md, crate map and "Where to start reading".
- Tests: those of "Done when" but the reverb's; behind and ahead are centred; pitch 2
  ends in half the time and doubles the frequency; a clip of another rate keeps its
  frequency; a slot is free again after its sound; a sound that starts occluded has no
  bright first block; the 65th sound is not played; a jump in a target makes no step
  between samples above what a 10 ms ramp gives; output stays within ±1 with 64 loud
  voices; 1, 2 and 6 channels.
- Decisions:
  - Beside `voices.rs` and `mixer.rs`: `shared.rs` (the slots, atomics and the start message both
    halves use), `settings.rs` (`AudioSettings`, which `play` and `update` take) and
    `metrics.rs` (`AUDIO`, `AUDIO_MIX`, `AUDIO_VOICES`, as the other crates keep their names;
    `hive` records them in step 6).
  - The volume choice is an enum `Volume` with `factor()`, listed as `off`, `25%` to `100%`; an
    index out of range is 100 %, the default (contract 4).
  - `Voices::play` returns whether the sound was started, so that the limits can be tested, and
    `Voices::playing` counts the busy slots, for the gauge `audio.voices`.
  - `play` ignores numbers that are not finite and clamps volume and pitch to the Game API's
    ranges again, so that no caller of this crate can make the output NaN or a voice that never
    ends. A camera rotation of zero or not finite counts as none and a position not finite as
    the origin, as `view_projection` does.
  - `occluded` is asked only for a sound that is in range, has a free slot and with occlusion on.
  - `play` stores the master volume too, so that a sound started before the first `update`
    follows the settings. `render` takes the volume with no ramp when no voice was under way,
    so a stale one is not faded out of at the start of the next sound. Step 4 must count a
    sounding reverb as under way.
  - A ramp ends on its target when within 1e-4 of a gain (-80 dB) or 1 Hz of a cutoff, which also
    keeps gains from becoming denormals, or when a step no longer moves the `f32`. From the
    review: at 96 kHz and above a ramp stops moving farther off than those thresholds, and the
    low-pass's coefficient, an exponential computed only while the cutoff moves, would be paid
    on every sample. The test covers 48 to 384 kHz.
  - The low-pass's state under 1e-15 becomes 0, the plan's threshold for the reverb.
  - A voice ends at the clip's last sample, interpolating towards 0 past it; what is left in its
    low-pass is dropped, since a sound's file ends near silence.
  - `render` mixes 128 frames at a time in stack buffers, so it allocates nothing for any
    number of channels; the limiter is applied to each side before the mean of one channel.
  - `channel(0)` is taken as 1 Hz: no panic and no division by 0.
  - `RoomSound` is in `voices.rs`; `send`, `wet` and `decay` are stored and not yet read.
  - Tests of what is heard are in `tests/mixer.rs`, through the public API; those of the stored
    targets are unit tests. "No bright first block" compares with the clear sound's first block,
    since a low-pass starting from silence overshoots its own steady level.
  - The benchmark's voices play 44.1 kHz clips with every gain and cutoff ramping, the most a
    voice does; it measures 296 µs for 480 frames without the reverb.

## 4. feat(audio): add reverb from the surroundings
- Status: done
- Changes: `hive-audio` (`reverb.rs`, `room.rs`, `mixer.rs`, crate docs, the full `mix/64_voices` benchmark).
- Tests: the decay of "Done when" at 0.3, 1 and 3 s and at 44.1 and 48 kHz; it is stable
  for 30 s of loud noise at the longest decay; it reaches exact silence; a closed box
  gives wet 0.5, a flat floor 0, an open sky 0 with finite numbers throughout; a larger
  room decays longer; 8 calls of `probe` refresh all.
- Decisions:
  - `Room::sound()` gives the `RoomSound`, `Room::default()` is a room not looked at, and
    `Room::REACH` (32 m) is public so that `hive` casts no farther (step 6). `probe` also
    counts a distance beyond it, negative or not finite as no hit.
  - The lattice is `y = 1 - (2i + 1) / 32`, each point turned by the golden angle; `probe`
    takes them in order, so a new `Room` sees from the top down during its first 8 frames.
  - Each side sums what comes out of the lines, before their gains and low-passes.
  - A line's gain is computed from its length in whole samples and the true rate, so the
    decay time holds at any rate. Lengths are at least 1 and are scaled for at most 384 kHz,
    the highest device rate, so that a wild rate cannot allocate gigabytes.
  - The mixer takes a wet level within 0 to 1 and a decay time within the 0.3 to 3 s that
    `Room` gives (`RoomSound` is public and a decay without bound would not be stable); a
    number that is not finite counts as the smallest.
  - "Silent" is as many samples in a row as the longest line in which every value written
    and every low-pass state was 0: then all lines hold zeros, with no scan of them.
  - For the master volume's ramp, the reverb is under way (step 3's note) while it holds
    something and its wet level is above 0: a tail nobody hears does not hold back the
    volume of the next sound.
  - A line's gain and the wet level end their ramps with the voices' `approach` and snap of
    1e-4.
  - Room's constants are in `room.rs`; the decay limits are shared with `reverb.rs`.
  - The decay test and those of stability, silence and ramps are unit tests of `Reverb`, so
    that they measure the network without the dry sound and the limiter; what the mixer adds
    (echo after a sound, none with reverb off, the send of a muffled sound, the volume ramp
    on a tail) is tested through the public API. The
    decay measures 0.29, 0.87 and 2.57 s at 44.1 kHz and 0.29, 0.86 and 2.56 s at 48 kHz for
    0.3, 1 and 3 s, as the plan simulated.
  - `mix/64_voices` now has the reverb on with wet level and line gains ramping: 377 µs for
    480 frames (296 µs without the reverb in step 3).


## 5. feat(platform): open the sound output
- Status: done
- Changes: `hive-platform` (`audio.rs`, feature `audio`, crate docs), `Cargo.toml`; `hive`'s
  feature `client` turns `audio` on, so that the gate compiles and tests it from here;
  README (the ALSA headers).
- Tests: the choice of configuration and the conversion to `i16`, as pure functions; opening
  on a machine with no device is an error, not a panic (the test accepts either result).
- Decisions:
  - `open` starts the stream, and a failure to start that cpal returns is its error: cpal
    builds streams stopped, and an output that is open and silent until told to play would be
    a trap. Step 6 calls `set_playing` for the pauses. From the review: not every start failure
    comes back there. WASAPI only queues the start, so one arrives afterwards, through the log
    and the lost flag, as `open`'s `# Errors` says.
  - The host is the first of `cpal::ALL_HOSTS` that opens, not `cpal::default_host`, which
    panics where there is none (a browser without Web Audio), and so needs no `cfg`.
  - `AudioError` is `NoDevice`, `NoFormat` and `Device(message)`: no cpal type is public, as
    cpal is this module's business.
  - From the review, beyond the plan's words ("the default if `f32`, else the first `f32` or
    `i16` one"): an `i16` default is also taken as it is, and otherwise a range with the
    default's number of channels comes before an earlier one. ALSA lists channels ascending, so
    the first one could be mono on a stereo device, and panning would be lost.
  - That range is opened at the default's rate if it has it (the device's own, so no
    resampling by the system), else 48 or 44.1 kHz, else its highest. The supported ranges are
    asked for only when the default is neither format or there is none.
  - `i16` is `sample * 32768`, rounded and saturating (NaN is 0): the factor `hive-assets`
    divides by when it decodes.
  - The buffer of the conversion takes the size of the first call with samples; a longer call
    is filled in pieces of that size, which are whole frames, so it never grows again.
  - From the review, beyond the plan's two kinds (`DeviceNotAvailable`, `StreamInvalidated`):
    every error of the running stream is a loss but `Xrun`, `DeviceChanged` and
    `RealtimeDenied`, because WASAPI's thread ends on any error of its loop, such as
    `HostUnavailable` when the audio service restarts. Kinds added by cpal later count too.
    ALSA's thread goes on after some of these, so there a reopen may be needless; step 6 limits
    how often it reopens.
  - `UnsupportedOperation` returned by `set_playing` is not a loss: many ALSA devices cannot
    pause and keep playing, and each pause would otherwise reopen the output. Every kind of
    error is logged the first time only, the losses included.
  - `take_longest_fill` covers the whole callback, the conversion to `i16` included.
  - ARCHITECTURE.md (crate map and "Where to start reading"), not in the step's list, names the
    new entry point, as CLAUDE.md asks.
  - The test of opening runs on the real device where there is one, with a silent fill; the
    rest (configuration, conversion, loss, log once, longest fill) is tested without one.

## 6. feat(hive): play the sounds of the game
- Status: done
- Changes: `hive` (`client/audio.rs`, `app.rs`, `client.rs`, the panel's groups);
  ARCHITECTURE.md, a paragraph on sound; the scenes `panel` and `streaming` are looked at.
- Tests: a broken WAV stops `run`, naming it; `occluded` for a wall between, open air, the
  ground under a step, a block just placed, and a hole in a floor 5 m away and in a wall
  seen at an angle, both clear; when to open, retry and give up, as a state
  machine with no device; a benchmark opens nothing.
- Decisions:
  - The schedule of opening is a type of its own in `client/audio.rs` (`Schedule`), which
    touches no device and is tested alone. A benchmark puts it in the state of "never"
    (`Audio::disable`, from `App::measure`), so no flag is checked elsewhere.
  - "At most once a second" counts from the last attempt, the one that opened the lost
    output included. "5 times in a row" counts every attempt to open again, failed or not;
    only an output that lasted 10 s before its loss starts the count again. A failed first
    opening is not tried again, and only the first failure to open is logged.
  - The room is probed and the requests are taken in every frame, also with no output and
    in a benchmark, as the plan's "each frame" says; `audio` is recorded in all of them.
  - `audio.voices` is recorded every frame, 0 with no output. `audio.mix` only in a frame
    that got a time from the device: zeros would drag its mean down, as with `sim`.
  - `screenshot` runs the same `Audio`, never started and with no clip, so that the pictures
    with the panel list the group and the metrics without decoding or opening anything.
    The group is the last one, so in `panel` and `streaming` it is below the fold of the
    panel, which scrolls; only the metrics `audio` and `audio.voices` show.
  - On the web, a press is any key or mouse button going down, taken before the panel and
    Escape, so that a click on the panel counts too.
  - The pause follows `asleep` and `hidden`; an output opened while either holds is paused
    at once.
  - `occluded` looks at a face of an axis only if the listener is beyond it; on an axis
    where the listener is level with the cell, neither face is turned to it. The source's
    cell is the floor of its position, so a step at the top of a floor is in the air cell
    above.
  - Sounds are decoded in `run` after the textures, so a game with both broken is told of
    the texture first.
  - From the gate's limits on lengths and arguments, beyond the step: the app's textures and
    clips are passed together (`app::Assets`), the ticks of a frame are `App::tick`, and
    those of a screenshot `run_ticks`.

## 7. feat(sandbox): footsteps and the sounds of blocks
- Status: done
- Changes (its tests read `Runner::take_sounds`): sandbox (`sounds.rs`, `player.rs`,
  `editing.rs`, `main.rs`, assets), `scripts/make-sounds.mjs`, `.gitattributes`; README;
  ARCHITECTURE.md, the sandbox's entry.
- Tests: every file decodes; 23 m of walking make 10 steps, at 30 and 240 Hz; none while
  flying, standing or in the air; the sound is that of the block under the feet, also at
  an edge; a jump on flat ground plays one ordinary step on landing, a fall of 5 m one
  louder; breaking and placing play the right sound at the block's centre, and a click
  on nothing plays none; the beacon plays once a second at 30 and 240 Hz, stops with T
  and with its block.
- Decisions:
  - `sounds.rs` has `Materials` (the twelve ids by block, `Copy`, which `Editing` holds to
    sound its edits) and `Sounds` (the walk, the count of steps, the beacon and T's action).
    `editing::target` is the raycast that editing and the beacon share, and
    `player::ground` the block under the feet, beside the body's cells that it uses.
  - "Every file decodes" is a test of `crates/hive/tests/assets.rs`, not of the sandbox: a
    game depends on `hive` alone, the dev-dependencies included (the layers test), and
    `hive` exports no decoder. It decodes every WAV file under an `assets/` directory;
    the sandbox's test checks the twelve names and their order.
  - Sounds are named `sandbox:<block>_step1`, `_step2` and `_break`. Break and place are at
    volume 1, and breaking at pitch 1.
  - The block under the feet is looked for 0.01 below them; at an edge, the cells under the
    box are taken by x and then z.
  - A step's pitch is `1 + 0.1 * ((7n mod 11) / 5 - 1)` for the `n`th step: eleven values
    over the plan's range, and 11 is odd, so each of the two files gets all of them.
  - At 2.2 m the walked distance takes the remainder, the plan's subtraction for any tick
    shorter than two strides: at a very low tick rate the plain difference would grow and
    play steps while standing. A landing under 0.5 m does not start the distance again.
  - From the review: every tick that does not end walking (flying, waiting to land, a flight
    playing) forgets the walk, its distance and height, in one place in `tick`. Without it a
    stale height or distance would sound when the player walks again. (A body left behind is
    silent anyway: `stand` does not go through `Sounds::walk`.)
  - The beacon's second is the tick rate in ticks. Its time goes on while its chunk is not
    loaded. It keeps sounding while a flight plays, which only ignores T. T with no target
    places nothing.
  - The script's peaks are 0.6 of full scale for steps and 0.8 for breaks, each file fading
    out over 10 ms; the materials' bands, decays and tones were chosen as plausible numbers,
    nobody having listened to them yet.
  - The sounds' tests use the harness of `player.rs`'s tests, made `pub(crate)`.
