# 0029. The microphone is the player's, and is heard only as echo

Status: Accepted
Date: 2026-12-24

## Context

M10b captures the player's voice, plays its echo and tells the game how loud it is.
A microphone is private: who turns it on, and where its samples can go, must be
settled before any game can rely on it. ADR 0028 left the capture on the web to
`hive-platform`, since cpal has none there. The microphone and the sound output are
two devices with two clocks, which drift apart.

## Decision

**Only the player turns it on**, with a setting of the engine that is off at every
start. A game can neither turn it on nor learn that it is off, which looks like
silence. Capture stops, and the device is released, when the setting goes off, the
window is minimized or hidden, or the device or the sound output is lost. A loss while capturing also turns the setting off, so
that no other microphone goes live by itself. After a pause the system's default
microphone of that moment is opened.

**The samples go to the mixer and nowhere else**: not to the game, a file, the log or
a network. The mixer gives them to the reverb only, so the voice itself is never
played: in the open there is nothing to hear.

**The game gets one number per tick**, `TickInput::voice`, a `Loudness` from 0 to 1:
the highest since the previous tick, or the previous one again if none was measured
since. It is part of the command of ADR 0005, so it is replayed, sent to a server and
passed to a module as the rest of the input is.

**`hive-platform` captures**: with cpal on native; on the web with `getUserMedia` and a
small `AudioWorklet` that posts blocks of samples to the main thread, where the mixer
runs. **`hive-audio` joins the two clocks**: a ring of atomics that neither side waits
on, read at a speed corrected by at most 0.5 %.

## Consequences

- A game that needs the voice must ask the player to turn it on. If one must know
  whether it is on, a later ADR adds that.
- Voice chat is a different decision (samples on a network) and needs its own ADR.
- **Speakers feed the echo back into the microphone**, and in a large closed place it may
  howl; the limiter keeps it within range. The player is told to wear headphones. On the
  web the engine asks the browser to cancel echo, but does not count on it: whether a
  browser cancels sound made with Web Audio is not established. Cancelling it ourselves
  is a goal of a later phase (ROADMAP).
- The microphone runs only while the sound output does: a machine that cannot play
  sound gives the game no loudness.
- The echo is late by what both devices buffer, about 40 ms on desktop and 130 ms on
  the web (estimates). It is heard as a wall farther off, not as a fault.
- The engine gains a small JavaScript file, embedded in the build.
- The loudness depends on the device and its gain, so a game should let the player
  adjust any threshold on it.

## Alternatives considered

- **The game turns it on:** fewer steps for the player, but any game or mod could listen.
- **Samples in the Game API:** voice effects and recognition in games, but no way to
  promise where a voice goes, and far more data per tick.
- **Loudness outside `TickInput`:** the simulation would depend on something that is
  not in its input, which breaks replay and servers (ADR 0004).
- **`ScriptProcessorNode` on the web:** no JavaScript file, but it is deprecated and
  loses samples whenever a frame is slow.
- **No clock correction, skipping or repeating samples instead:** simpler, but clicks.
- **Lowering the voice while the game is loud:** stops the howl, but also cuts the voice
  of players with headphones. The owner preferred headphones now, real cancelling later.
