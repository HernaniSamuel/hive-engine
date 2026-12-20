# 0009. Mouse look: summed per tick, and shown ahead in `present`

Status: Accepted
Date: 2026-12-20

## Context

ADR 0005 makes `TickInput` the one command the simulation receives each tick,
and says analog input (mouse look, from M2) is added to it as fields. Ticks
run at 30 Hz by default (33 ms). If the camera turns only on ticks and
`present` interpolates between the last two ticks, a mouse movement shows on
screen between one and two ticks after it happened: up to 66 ms on top of the
frame's own latency, which players feel as a "heavy" view. Position does not
have this problem to the same degree: it follows held keys, and
interpolation hides the tick steps.

ADR 0003 forbids callbacks from the engine into game code and requires plain
data; ADR 0004 says presentation never changes game state.

## Decision

`TickInput` gains `look: Look`: the mouse motion summed over every motion
event since the previous tick's input was taken, as two `f32` (x to the
right, y downwards), in the units of winit's `DeviceEvent::MouseMotion`
delta: unaccelerated device counts on desktop where the platform offers
them, and on the web the browser's `movementX`/`movementY` scaled by the
display's scale factor. The unit therefore varies by platform, mouse and
display scaling. Motion counts only while the engine has captured the
cursor (a click in the window, released by Escape, by losing focus, or on
the web by the browser leaving or refusing pointer lock); otherwise `look`
is zero. `Look` stores the two values as bits, so `TickInput` keeps `Eq`.

`Game::present` takes a `PresentInput` instead of a bare `alpha`:
`PresentInput { alpha, look }`, where `look` is the motion collected **since
the latest tick's input was taken**, which the next tick will receive. A game
shows its view as the orientation of its latest tick plus that pending
motion, put through the same function the tick uses (limits such as a
pitch clamp included), and does **not** interpolate orientation between
ticks; it still interpolates position. When the next tick applies the
same motion, the picture does not move: what was shown ahead becomes state.

The game turns the units into angles with its own sensitivity (a parameter,
ADR 0007), because the units differ by platform and by mouse.

## Consequences

- The view turns on the frame the mouse moves, at any tick rate, with no
  extra state in the engine and no camera model in the Game API: a vehicle
  or a third-person camera uses the same two numbers differently.
- `present` remains a pure function of game state and plain input
  (`&self`); the pending motion is input, not state.
- Every game changes its `present` signature once, now; later present-only
  inputs (a cursor position, the window's aspect) can join `PresentInput`
  without another break.
- The same mouse gives a different speed on desktop and web; sensitivity is
  tuned per platform by the game or the player.
- `TickInput` grows by 8 bytes. In multiplayer the server receives the
  summed motion; client-side prediction of the view is exactly what
  `present` does here.

## Alternatives considered

- **Motion only on ticks, orientation interpolated:** no API change to
  `present`, but one to two ticks of view latency (33 to 66 ms at 30 Hz).
- **The engine keeps yaw and pitch and sends them as absolute angles:**
  immediate response, but it ties the Game API to one camera model.
- **Raising the tick rate for responsiveness:** costs simulation time on
  every client and on the server, and still lags at any rate below the
  frame rate.
