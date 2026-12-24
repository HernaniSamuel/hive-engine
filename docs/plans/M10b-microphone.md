# Plan: M10b Microphone

Status: Approved
ADRs: 0029 (builds on 0003, 0004, 0005, 0027, 0028)
Implementer model: sonnet
Base: 2a30e2cbf9094faf5a09a97bb9d8570e1e88e2fd
Goal: microphone capture, off by default, played back as the echo only, with its loudness given to the game per tick like any other input.

You hear and see (`cargo run -p sandbox`, and in a browser; with headphones):
- The panel's group `audio` has three new sliders for the echo and `reset to default`:
  dig a room by hand, walk in it, and move them until the echo is right (issue #35).
- `microphone` in the same group, off. Turn it on (the browser asks for permission)
  and speak in a closed room: your voice echoes. In the open you hear nothing.
- The number `audio.voice` moves as you speak. Shout, and the targeted block breaks.
- The agents check the panel with a new scene, `sound`: the shapes under a picture tall
  enough for the whole panel, whose `audio` group is below the edge of `panel`. That one
  and `streaming` change only by the metric `audio.voice`; no other picture changes.

Done when:
- The gate passes; the reference images are unchanged.
- Tests that render the mixer: a voice is heard with a wet room and is exact silence
  with a dry one or `reverb` off; a 440 Hz voice captured at 44.1 kHz and at 48 kHz
  leaves the ring at 440 Hz within 1 %; with a capture clock 0.1 % fast and 0.1 % slow, 60
  simulated seconds have no gap after the start, and the delay stays bounded.
- `cargo bench -p hive-audio`: `mix/64_voices_and_microphone`, 480 stereo frames at
  48 kHz, under 1 ms on the development machine; `mix/64_voices` before and after.
- Manual, by the owner, on desktop and in a browser: everything above; the voice's echo
  has no clicks or gaps over a minute; the system's or browser's microphone indicator
  goes off when the setting does and when the window is minimized or the tab hidden;
  refusing the permission turns the setting back off and the game goes on; unplugging
  the microphone, or a headset that is also the output, does the same while
  it captures, and no other microphone opens by itself then.
- The owner has chosen the three echo values by ear; they are the defaults in the code.

Out of scope:
- Echo cancelling of our own: a later phase (ROADMAP). Until then, headphones.
- How much each block absorbs sound: later, from the comment on #35.
- Voice chat, choosing the input device, saving settings: no milestone yet.
- Issues #32, #33 and #34: separate fixes.

Defaults taken without asking:
- The setting is off again at each start, and goes off if the microphone is refused or
  lost, or if the sound output is lost while it is on (changing the default output does
  that on Windows): the player turns it on again, so that no other microphone goes live
  unasked. Minimizing or hiding leaves the setting on, and the microphone opens again
  after: the system's default one, which may be another if it was changed meanwhile. A browser that does not remember the permission may then ask again; accepted,
  since releasing the device matters more.
- A Bluetooth headset may change its profile when its microphone opens, which could lose
  the output and so turn the setting off each time. Not verified; if the owner's does,
  it becomes an issue.
- An unfocused but visible window keeps capturing, as it keeps playing sound.
- The browser is asked to cancel echo, with no promise that it does (ADR 0029), so
  headphones are advised on the web too; its noise suppression and automatic gain are off,
  since they would change the loudness and the echo.
- `microphone gain`: 50, 100, 200 or 400 %, because microphones differ a lot. It scales
  the echo and the loudness alike.
- Channels of a stereo microphone are averaged.
- Benchmarks and screenshots never open a microphone.

## Design

**`hive-diagnostics`** (contract 4). `SettingsVisitor` gains `slider(&mut self, label:
&'static str, range: RangeInclusive<f32>, default: f32, value: &mut f32)`. A visitor may
write any `f32`, so the struct clamps to the range and takes a number not finite as the
default. The panel draws a slider, and `reset to default` under a group that has at least
one; it writes the default of every slider of that group and touches nothing else.

**`hive-audio`, the echo.** `AudioSettings` gains, and loses `Eq` for:

| Field | Label | Range | Default | Now |
|---|---|---|---|---|
| `echo_level` | `echo level` | 0 to 2 | 1.0 | `MAX_WET` 0.5 |
| `echo_shortest` | `echo shortest (s)` | 0.1 to 3 | 0.8 | `MIN_DECAY` 0.3 |
| `echo_per_metre` | `echo per metre (s)` | 0 to 1 | 0.3 | `SECONDS_PER_METRE` 0.2 |

The defaults are the milder proposal of #35, about -22 dB in dug tunnels against -38 to
-49 dB now. `Room::sound(&self, &AudioSettings)` uses them; `MAX_DECAY` stays 3 s. The
reverb accepts a wet level up to 2 and a decay time from 0.1 s: the wet level is outside
its loop, so the network stays stable.

**`hive-audio`, the voice** (`microphone.rs`). The shared state gains a ring of 32,768
samples (`f32` in atomics, allocated once by `channel`).

```rust
impl Voices {
    /// Where to plug a microphone in; what an older one feeds is no longer heard.
    pub fn microphone(&mut self) -> MicrophoneJack;
    /// The highest loudness since the last call; `None` if nothing was measured.
    pub fn take_loudness(&mut self) -> Option<f32>;
}
pub struct MicrophoneJack { /* Send + 'static; holds the shared state */ }
impl MicrophoneJack { pub fn connect(self, rate: u32) -> MicrophoneFeed; }
pub struct MicrophoneFeed { /* Send + 'static; goes to the capture's thread */ }
impl MicrophoneFeed { pub fn write(&mut self, samples: &[f32]); } // mono
```

`Voices::microphone` needs no rate, because the capture knows it only later, on the web
after a promise. The jack it returns is owned and goes into the closure that `hive` gives
to `Microphone::open`: `move |rate| { let mut feed = jack.connect(rate); move |s: &[f32]|
feed.write(s) }`.

- `write` neither allocates, locks nor panics. Each sample, times the gain, is clamped to
  ±1, and one that is not finite becomes 0. It stores the samples, then the count written
  (release; the mixer reads it with acquire): a `usize` that wraps, harmless since only
  wrapping differences are used and the ring's length is a power of two. It never waits: a
  mixer that stopped reading loses the oldest. Dropping the feed ends the voice. A
  generation number, raised by each `microphone`, silences an older feed, forgets its
  loudness and tells the mixer to start over.
- *Loudness*: the RMS of each 10 ms, the highest kept in an atomic until taken.
- *The mixer's reader* interpolates linearly at a fractional position. All in samples of
  the microphone: `fill` is what waits at the start of a `render`, `target` = the largest
  `render` so far + the largest `write` so far + a margin, at most half the ring. It
  starts once `fill >= target`. Its step is `rate / output rate * (1 + c)`, with `c = 0.01
  * (mean fill - target) / target` clamped to ±0.005. The mean is an exponential average
  with a time constant of 1 s that begins at `target`, so `c` begins at 0. If the ring
  runs dry it holds the last sample while a gain falls to 0 over the 10 ms ramp, the
  margin (5 ms at first) grows by 10 ms up to 100 ms, and it waits for `target` again. If
  `fill` passes `2 * target` + 100 ms (a slow frame on the web), at most three quarters of
  the ring, it reads on while the gain falls to 0 over the ramp, then jumps to `target`
  and rises again. A start rises from 0 in the same way.
- The voice is added to `send`, the reverb's input, and to nothing else.
- `AudioSettings` gains `microphone: bool` (off) and `microphone_gain: MicrophoneGain`
  (default 100 %); `Voices::update` passes the gain on. The metric `audio.voice` is a
  gauge: the loudness in percent.

**`hive-platform`, `microphone.rs`** (feature `audio`).

```rust
pub enum MicrophoneState { Opening, Open, Failed(MicrophoneError) } // Failed: also lost
pub enum MicrophoneError { NoDevice, NotAllowed, NoFormat, Unsupported, Device(String) }
impl Microphone {
    /// `make` gets the sample rate, in Hz, and gives what takes mono samples.
    pub fn open<F>(make: impl FnOnce(u32) -> F + 'static) -> Self
    where F: FnMut(&[f32]) + Send + 'static;
    pub fn state(&self) -> MicrophoneState;
    pub fn resume(&self);
}
```

It never blocks for a permission: failures show in `state`. Dropping it stops the capture
and releases the device, also while the browser is still asking.
- *Native*: errors of the running stream are judged by the output's `is_loss`, so a glitch
  or a changed device that keeps running is no failure. cpal's default input device, `f32`
  or `i16`, chosen as the output's configuration is (`choose_config`, shared); the first
  call sizes the mixing buffer. Opening may take tens of milliseconds, once, when the
  player turns it on.
- *Web*: `getUserMedia` (`echoCancellation` on; `noiseSuppression` and `autoGainControl`
  off), an `AudioContext` of its own at its default rate (Firefox refuses to join another
  one), and `microphone.js`, an `AudioWorkletProcessor` that posts 1024 mono samples at
  a time, embedded with `include_str!` and loaded from a `Blob` URL. Its silent output is
  connected to the destination, without which some browsers do not run it. A track that
  ends is `Failed`; no `mediaDevices` (a page not served securely) is `Unsupported`.
  `resume()` is called once the context is built, and `Microphone::resume`, which does
  nothing on native, calls it again from each later press (`Audio::press`). The state is
  `Opening` until the context says it is running, never `Open` with nothing coming in.
  Dropping stops the tracks, closes the context and clears the handlers.

**`hive`, Game API** (headless too), `input.rs`:

```rust
pub struct Loudness(u32);                 // the bits of an f32, so `TickInput` stays `Eq`
impl Loudness { pub const ZERO: Self; pub fn new(f32) -> Self; pub const fn get(self) -> f32; }
pub struct TickInput { /* ... */ pub voice: Loudness }
impl Runner { pub fn input_voice(&mut self, loudness: Loudness); }
```

`new` clamps to 0..=1 and takes NaN as 0. `InputCollector::take` gives the highest
loudness reported since the previous take, or the previous tick's again if none was, so
several ticks in one frame agree. Losing the focus leaves it alone.

**`hive`, `client/audio.rs`.** `Audio::listen(now, &mut AudioSettings, &mut Runner)` runs
in each frame before the ticks and opens or closes the microphone: open while the setting
is on, the loop is awake and the output is open. No frame runs while the loop sleeps, so
`Audio::set_awake(false)` itself drops the `Microphone`, and the next `listen` opens
another. `Failed`, an output that will never open, or an output lost with the setting on,
whichever is seen first, logs why once and sets `microphone` to off. An output not open
yet only waits. Before it opens a microphone it
checks the output's `is_lost`, which `Audio::frame` would see only later. It reports zero
in each frame until the open microphone's first `Some` from `take_loudness`, so what was
said before minimizing reaches at most the ticks of the first frame that runs any; from then on it reports
what `take_loudness` gives, and
nothing for `None`. `Audio::frame` records `audio.voice`, 0 in a screenshot. No sample is
logged or kept.

**Sandbox.** `editing.rs`: a voice at or above `sandbox:shout` (a slider, 1 to 100 %,
default 20) breaks the targeted block through the same path as the left button. It acts
once, and again only after the voice has stayed under half of that for 0.2 s: `(hz /
5).max(1)` ticks in a row, the `period` that a held button already uses. It works wherever
the left button would. README: the sliders, the microphone, headphones.

**Larger scales, portals:** nothing here has a position; the echo is that of the room the
listener is in.

Dependencies:
- `js-sys` 0.3.107, web only, in `hive-platform`: the arrays of samples. Already in the
  lock file through `web-sys`.
- `web-sys`: more features (media devices, streams, audio context and worklet, message
  port, blob, URL). The calls above were compiled for `wasm32-unknown-unknown` while
  planning, not run. The feature `audio` of `hive-platform` now needs `wasm-bindgen`,
  `wasm-bindgen-futures` and `web-sys` too.

## 1. feat(diagnostics): add sliders to the settings
- Status: done
- Changes: `hive-diagnostics` (`settings.rs`), `hive` (`client/panel.rs`) and every
  visitor in tests; ARCHITECTURE.md, contract 4.
- Tests: a slider is listed in order and its change lands; the panel draws it, and
  `reset to default` restores the sliders of its group and neither its toggles nor
  another group; a group without sliders has no button.
- Decisions:
  - The panel's slider writes only what the user edits (`SliderClamping::Edits`): a value
    set in code outside the range is left to the struct to clamp, as the panel leaves a
    budget or a choice index it did not touch.
  - `reset to default` is a second visit of the group with a visitor that writes only the
    sliders (`ResetSliders`), so `Settings` needs no method of its own and the struct's
    clamping applies to what is written.
  - The button is right under the group's fields, above the notes about the chunks, and
    inside the group's `push_id`, so two groups' buttons are apart.
  - `slider` has no default body: a visitor that ignored sliders without saying so would
    hide a field.
  - The panel's tests use a group of their own (`SliderSettings`): a slider added to
    `TestSettings` would give every older test a reset button. A test also checks that a
    press on the rail writes the value and that drawing alone rewrites nothing.

## 2. feat(audio): tune the echo on the panel
- Status: done
- Changes: `hive-audio` (`settings.rs`, `room.rs`, `reverb.rs`), `hive`
  (`client/audio.rs`), the sandbox (`main.rs`: the scene `sound`: the picture of
  `panel` at 1280 by about 1600, as tall as it takes to show the `audio` group) and the list of scenes in
  CLAUDE.md. The body cites #35. Look at the scene `sound`.
- Tests: the three values reach `RoomSound`; wild values are clamped; the reverb's decay is
  still the time asked, now for 0.1 s too, and it is bounded at a wet level of 2.
- Decisions:
  - `AudioSettings::echo` (crate private) gives the three values within their ranges, not
    finite ones as the defaults, and both `visit` and `Room::sound` use it: the fields are
    public, so a game may set any number, and `f32::clamp` panics on a shortest time above
    the longest.
  - The limits `MAX_WET` 2, `MIN_DECAY` 0.1 and `MAX_DECAY` 3 stay in `room.rs`, shared by
    the sliders' ranges and the reverb's clamps, so the two cannot differ. The defaults
    and the ranges as `RangeInclusive` are constants of `settings.rs`.
  - In the open the decay time is `echo_shortest` (with no wet level), as it was
    `MIN_DECAY` before.
  - The sliders are listed after `occlusion`, so the older fields keep their places.
  - `Voices` takes a `RoomSound` as before: only `Room::sound` gained the settings.
  - The scene `sound` is exactly 1280x1600: the panel ends near row 1310 now, which leaves
    room for the metric and the two fields of the later steps. Its narrower view leaves
    only a corner of the cube of the chosen block, noted where the docs list the scenes.
  - The scene's test compares its `Screenshot` with that of `panel` and renders nothing:
    the other scene tests already draw with the panel.
  - The reverb's decay test now counts from the first echo, not from the impulse: the
    shortest line is silent for some 22 ms, over the test's 20 % tolerance at 0.1 s. The
    tolerance is unchanged.
  - README is left to step 7, which the plan gives the sliders' text to.

## 3. feat(hive): give games the loudness of the voice
- Status: done
- Changes: `hive` (`input.rs`, `collector.rs`, `runner.rs`, `lib.rs`); ARCHITECTURE.md,
  "Simulation and presentation".
- Tests: the highest of several reports; the same value for ticks with no report between;
  zero at the start and one tick after a report of zero; clamping and NaN; `TickInput` is
  `Eq`; it builds without `client`.
- Decisions:
  - `InputCollector::voice(Loudness)` is public, as `look` is, and `Runner::input_voice`
    forwards to it: `InputCollector` is a public type that may be driven without a
    `Runner`.
  - `Loudness::new` keeps only values above 0 and caps them at 1, instead of
    `f32::clamp`, which lets a NaN and -0.0 through; -0.0 has other bits than `ZERO`, and
    `Eq` compares bits.
  - The collector keeps what was heard since the last `take` as an `Option` apart from
    the value last given, so that no report (repeat) differs from a report of zero.
  - `Loudness` lives in `input.rs` and is exported at the root, beside `Look`. It has no
    `Ord`: the one comparison is in the collector.
  - Besides the collector's and the type's tests, one in `runner.rs` checks that the ticks
    of one frame agree and that a frame of no ticks keeps the report. The build without
    `client` is the gate `headless`.

## 4. feat(audio): echo a voice fed from another thread
- Status: done
- Changes: `hive-audio` (`microphone.rs`, `shared.rs`, `voices.rs`, `mixer.rs`,
  `settings.rs`, `metrics.rs`, the benchmark, crate docs); ARCHITECTURE.md, "Simulation and
  presentation" and "Where to start reading". The two new settings are not
  listed to the visitor yet.
- Tests: those of "Done when"; running dry and recovering, and a backlog that jumps, with
  no step above what the ramp allows; an older feed is not heard; the loudness of a sine
  is its RMS and a short peak is not lost; samples not finite; feed and mixer on two
  threads. The benchmark fills the ring past `target` and asserts that the voice sounds
  before it measures, and keeps feeding it.
- Decisions:
  - `cargo bench -p hive-audio`, development machine: `mix/64_voices` 389 and 390 µs before
    this step (two runs of 70ff430), 383 µs after; `mix/64_voices_and_microphone` 385 µs.
    The voice's cost is within the noise between runs, and both are under 1 ms.
  - `microphone.rs` holds the whole voice: the shared state (`Capture`, a field of
    `Shared`), the jack, the feed and the mixer's `Reader`, so the two sides of the ring
    are read in one place.
  - The voice goes into `send` with a gain of 1, as a sound of volume 1 at the ears does,
    and follows the master volume through the reverb, as any echo.
  - "The 10 ms ramp" is the mixer's own (`approach`, a time constant of 10 ms), so a fade
    to exact 0 takes some 90 ms. A linear ramp of 10 ms would be a second kind of ramp.
  - The reader reads only with 2 samples or more waiting and no more than the ring holds,
    else it holds the last one: one rule for a dry ring, a lapped one and a count read
    out of order. More than the ring holds while playing is a backlog.
  - A start reads from exactly `target` behind the writer, skipping any excess, as the
    jump of a backlog does; the mean then starts true and the correction at 0.
  - A dropped feed fades out while it reads on; a replaced one holds its last sample, since
    what follows in the ring is the newer feed's. Neither grows the margin. A new
    generation also resets the margin and the largest `render`.
  - The margin grows only when the ring runs dry while playing.
  - `write` stores the rate with the samples, not `connect`: a jack that was replaced
    before it connected then changes nothing.
  - The check of the generation is at the start of `write`: a `write` under way on another
    thread while `Voices::microphone` is called may still land. It costs at most one block
    of the old feed, clamped like any; `hive` drops the old capture before the next.
  - The loudness is an atomic of the float's bits plus 1, 0 for none: `fetch_max` and
    `swap`, with no loop of our own. Its window is `rate / 100` samples and carries over
    from one `write` to the next; a window not finished is not reported.
  - The gain is 100 % until the first `Voices::update`.
  - `target` is at least 2 samples, what interpolation needs.
  - `MicrophoneGain` has only `factor()`: the names and the index the panel needs come in
    step 6 with the listing, or they would be dead code now.
  - `Debug` of the shared state leaves the samples out: they are the player's voice.
  - The reader's tests are in `microphone.rs` and look at what it adds to `send`: in the
    mixer's output only the echoes are heard, whose tails would hide a gap or a click.
    `tests/mixer.rs` has what is heard through the public API.
  - The bound on a step is the sine's slope at the fastest speed plus the ramp's step. A
    backlog is written in blocks of 480, as a slow frame finds it: one long `write` would
    raise the target instead.
  - The benchmark feeds its voice at 44.1 kHz, so it is resampled, asserts it is heard
    before the 64 sounds start, and writes one more block in the setup of each iteration,
    outside what is measured.

## 5. feat(platform): capture the microphone
- Status: done
- Changes: `hive-platform` (`microphone.rs`, `microphone.js`, `audio.rs`, crate docs,
  `Cargo.toml`), `Cargo.toml`; ARCHITECTURE.md, crate map and "Where to start reading".
- Tests: averaging channels and converting `i16`; errors map to their kinds. No test
  opens a real microphone: a gate must not record whoever runs it. The web part is only
  compiled by the gate; the owner's check covers it.
- Decisions:
  - Dependency: `js-sys` 0.3.107 (web only), for the sample arrays, the `Blob`'s parts and
    reading what the browser throws. The new `web-sys` features are in the workspace's list,
    as the older ones; the feature `audio` of `hive-platform` enables `js-sys`,
    `wasm-bindgen`, `wasm-bindgen-futures` and `web-sys`. No new package in the lock file.
  - `Microphone` wraps a private `imp::Microphone`, one inline module per platform in
    `microphone.rs`, so the public items and their docs exist once.
  - `audio.rs` shares `default_host` (moved out of `AudioOutput::open`, so that neither
    device calls the panicking `cpal::default_host`), `is_written`, `choose_config` and
    `is_loss` with the capture.
  - cpal errors: `DeviceNotAvailable` and `HostUnavailable` are `NoDevice`,
    `PermissionDenied` is `NotAllowed`, `UnsupportedConfig` is `NoFormat`, the rest `Device`
    with cpal's words. A device unplugged while it captures is not always `NoDevice`: on
    Windows cpal gives `StreamInvalidated`, so `Device`, when another default microphone
    exists (from the review). It is a loss either way. `StreamInvalidated` is left as
    `Device`, since it does not say that there is no microphone. Browser errors,
    by `DOMException` name: `NotAllowedError` and `SecurityError` are `NotAllowed`,
    `NotFoundError` and `OverconstrainedError` (the constraints are not mandatory, so only
    with no device) are `NoDevice`, the rest `Device`.
  - A loss is not logged by the platform, since `hive` logs why it turns the setting off; the
    first one is kept. The errors a stream survives are logged once per kind.
  - On native the state is `Open` as soon as the stream has started: the call is synchronous
    and there is nothing to wait for. A failure to open is kept and given as `Failed`.
  - Native mono: the mean of each whole frame, through a buffer sized by the first call that
    has one, as the output's `i16` buffer; an incomplete frame is dropped, an empty block is
    not given. `i16` is scaled by cpal's conversion (32768).
  - On the web the channels are averaged in `microphone.js`, not by the node's down-mixing,
    so it needs no node options. It posts a copy of its block and reuses it.
  - `getUserMedia` is called inside `open`; the context is created only once it is granted,
    so a refusal creates none. `make` is called when the graph is about to be built.
  - `Opening` and `Open` follow the context's state both ways: a context the browser
    suspends later is `Opening` again. The first failure stays.
  - A failure on the web, while opening or capturing, releases the device at once, without
    waiting for the drop. What the browser holds is in one struct that the drop, the task and
    the handlers of a failure use (the handlers weakly, to make no cycle); after each wait
    the task goes no further if it was released. The release leaves those two handlers'
    closures to be dropped with the struct, so none is dropped while it runs (from the
    review).
  - A track that ends and a processor error are `Device`, with words of ours. The `Blob`
    is `text/javascript` and its URL is revoked once loaded.
  - A test checks that the script registers the name Rust asks for; `dom_error` is built for
    tests on native too, as `is_browser_key` is, so the web mapping is tested.

## 6. feat(hive): echo the player's voice
- Status: done
- Changes: `hive` (`client/audio.rs`, `client/app.rs`), `hive-audio` (`settings.rs`: the
  settings are listed); ARCHITECTURE.md, "Simulation and presentation". Look at the scene
  `sound`.
- Tests: with a fake microphone and output in `Audio` (no device): `set_awake(false)`
  drops the microphone with no `listen` after it, and waking opens another; the ticks of the
  second frame after waking get zero, also when the microphone opens at once and has
  measured nothing; an output lost while asleep opens no microphone; a failure and a
  lost output each turn the setting off, in either order; a benchmark never opens; the
  group lists the new fields.
- Decisions:
  - The devices are behind the traits of `client/devices.rs` (`Devices`, `OutputDevice`,
    `CaptureDevice`), with `Audio<D = Platform>`: the client's code names `Audio` as before,
    and the tests run it on fakes, so no test plays or records. A module of its own, since
    `audio.rs` is already long.
  - `Audio::listen` and `Audio::frame` handle a lost output in one method,
    `drop_lost_output`, which is what `listen`'s `now` is for: it closes the output and the
    microphone and plans the next attempt as `frame` did. Were it only noted by `listen`,
    `frame` could open a new output in the same frame.
  - A loss seen by `frame` is kept (`lost_with_microphone`, taken by the setting as it was
    in that frame) until the next `listen` turns the setting off: `frame` takes the settings
    by value, and the output may open again in that same frame, which would otherwise open
    a microphone unasked. A loss with the setting off is not kept.
  - "An output that will never open" is the schedule's `Silent`; a benchmark's disabled
    `Audio` is one, so it turns off a setting that nothing there turns on.
  - A capture is checked for `Failed` right after it opens, so a native failure to open
    turns the setting off in the same frame.
  - With no open capture the loudness reported is zero in every frame, the setting being
    off included, as `Runner::input_voice` asks and so that off looks like silence.
  - The gauge `audio.voice` is the last loudness reported, held through the frames that
    measured nothing, rounded to a whole percent.
  - The panel lists `microphone` and `microphone gain` (50%, 100%, 200%, 400%) after the
    echo's sliders, so the older fields keep their places; an index out of range is 100 %,
    as the volume's is its default. `reset to default` writes sliders only, so it leaves
    both alone.
  - README is left to step 7, as in step 2.

## 7. feat(sandbox): break the targeted block with a shout
- Status: done
- Changes: `examples/sandbox` (`editing.rs`, `main.rs`), `README.md`.
- Tests: one shout breaks one block however long; a second one after a pause breaks
  another, and a short dip does not; under the threshold nothing breaks; the threshold
  follows the slider; the same at 30 and 60 Hz.
- Decisions:
  - The whole shout is in `Editing` (`editing.rs`), which declares `sandbox:shout` itself, as
    the terrain declares its sliders, and breaks through the left button's `apply`. The
    slider is thus listed last in the panel's `Game` group, after the terrain's, and the
    tests of the declared parameters (`main.rs`, `terrain.rs`) gained it.
  - The slider is in percent (1 to 100, default 20), the unit of the gauge `audio.voice`,
    so a player reads one against the other. A voice counts at the threshold itself.
  - `Editing::read_params` is called on every tick, beside the game's own: a change of a
    parameter is given once, and nothing is edited while a flight plays.
  - "The voice has stayed under half" is strictly under half; a tick at half or more, a
    new shout included, starts the count again.
  - A shout with no block within reach is spent as any other: looking at a block while
    still shouting breaks nothing.
  - A shout and the left button on the same tick break one block, not two; the button's
    repeat is not touched by a shout.
  - While a flight plays the count does not advance, and a voice still loud when it stops
    breaks only if a shout was not already spent.
  - The tests look down a column of placed blocks, so that each break is counted.
  - `terrain.rs` and one line of ARCHITECTURE.md ("Where to start reading") changed beyond
    the files the step lists: a parameter count, and what `editing.rs` does.
  - The new slider is below the edge of the pictures of `panel` and `streaming`; in `sound`
    it shows under `Game`.

## 8. fix(audio): set the echo chosen by ear
- Status: todo
- Changes: the three defaults in `hive-audio`, `settings.rs`, with the values the owner
  gives after the manual check. Closes #35. Skipped, with a note in the final commit, if
  the owner keeps the defaults.
- Tests: those of step 2 that name a default.
