# 0028. Our own mixer, with cpal for the device

Status: Accepted
Date: 2026-12-23

## Context

Something must turn the sounds being played into samples: resample, place left
and right, muffle, add reverb and sum. Something must hand those samples to the
operating system or the browser. The reverb depends on the world around the
listener, and every subsystem must be optimizable on its own.

Without threads (ADR 0020), a WebAssembly module on the web can compute samples
only on the page's main thread.

## Decision

**The mixer is ours**, in `hive-audio` (layer 2): plain Rust that fills a buffer
of samples on request. It opens no device, reads no clock and has no `cfg`, so the
same code runs on native and web, and tests render sound and measure it with no
sound card.

**`cpal` owns the device**, behind the feature `audio` of `hive-platform`, where
the differences between platforms live. It asks for samples on a thread of its own
on native and on the main thread on the web.

`hive` joins them. Each frame it casts the rays (`hive-physics`) and gives
`hive-audio` the results as numbers, since crates of one layer do not depend on
each other. The mixer never waits: it shares atomics and a bounded queue with the
main thread, and neither locks nor allocates while it renders.

The headless build has none of this.

## Consequences

- One sound on every platform, and every part of it can be measured and replaced.
- Resampling, filters and reverb are ours to write and to tune.
- On the web a frame that takes longer than the buffered sound (2048 samples, about
  43 ms) is heard as a glitch, and sounds start about that much later than on
  native. If that proves audible in play, an `AudioWorklet` fed from the main thread
  is the way out, behind the same interface.
- A browser keeps sound off until the user presses something in the page, so the
  output opens at the first press there.
- cpal does not capture a microphone on the web: M10b needs its own code for it, in
  `hive-platform`.
- Linux builds need the ALSA headers (`libasound2-dev`).
- A machine with no sound device is not an error: the game runs in silence.

## Alternatives considered

- **`kira`:** a ready mixer with spatial sound and reverb, over cpal too, so with the
  same limit on the web. Less code, but the part we want to control is inside it.
- **The browser's own audio nodes on the web, cpal on native:** no glitches from slow
  frames, but two implementations that sound different, one testable only by ear.
- **cpal's `audioworklet` backend:** mixes off the main thread, but needs WebAssembly
  atomics, that is, a nightly toolchain and special HTTP headers (ADR 0020).
