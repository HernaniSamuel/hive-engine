# 0048. The sky is settings asked for in the tick, and the engine glides between ticks

Status: Accepted
Date: 2026-12-29

Amends 0038.

## Context

M19 brings a sky whose colors, clouds, wind and body (a sun or a black hole) the game
chooses while it runs. The values must cross the module boundary without breaking modules
already built (ADR 0033), appear on sliders, and be of the tick, so that a server can send
them and a recording can hold them (the roadmap's intentions). The sky and the clouds of
phase 3 will replace the shader and keep the values.

ADR 0038 says that a value that must move with the picture, "such as the sun", belongs in
`Frame`. But a new field of `Frame` changes its bytes, which raises the ABI's number and
refuses every module built before; a server calls no `present`; and a value of `Frame` has
no slider unless the game spends one of its 32 parameters on it.

## Decision

**Every value of the sky is a `Setting`**, with all the rules of ADR 0038: asked for on
every tick, one `f32`, the last module wins, the player's hand wins over all. A color is
three settings, its sRGB channels.

**The engine glides.** For the settings of the sky it draws, in each frame, the value
between those of the two latest ticks, `alpha` of the way, as games do with positions. The
two angles that place the body go the short way round. So the sun moves as smoothly as the
player does, and the sentence of ADR 0038 about `Frame` no longer holds for it. Other
settings go on being taken from the latest tick.

**The default is no sky.** `SkyAmount` goes from 0, the default, where the frame's flat
`clear_color` shows and nothing is painted, to 1, where only the sky does. A game that asks
for nothing looks as before.

**The kind of the body is two numbers, not a choice.** `BodyHole` goes from a bright disc
(0) to a dark one with a bright ring (1), and `BodyBend` says how far the sky bends around
it (0: not at all). A sun is 0 and 0. Settings stay plain numbers, and one kind can turn
into the other.

**The light on the blocks comes from where the body is**, in the measure of `SkyAmount`;
without a sky it comes from the fixed direction it always had. A body below the horizon
leaves only the ambient light. The light's color and strength are not settings yet.

**The wind is the game's; how far the clouds have drifted is presentation.** In each
frame the client adds the wind it draws with, glided or held by the player, times the time
of the simulation since the last frame. So the slider of the wind acts as any other. No tick
can read the drift, it is not saved, and it is not exact: of a frame that runs several ticks
only the last wind counts.

## Consequences

- No import, no message and no ABI number changes. A module built before M19 runs as it did;
  one that asks for a sky of an engine without it is at fault, as ADR 0038 says.
- Sliders, `--set sky.cloud_cover=0.8`, undo, the two sets and `copy state` come for free
  (ADR 0047). The price is 21 settings, 9 of them channels of colors.
- What a game asks for appears over one tick, never at once: a cut takes 33 ms.
- **Weather that differs from place to place** (a storm coming from afar) does not fit one
  number for the whole sky. It needs a request with a place, a new import; these settings
  are then the sky where nothing else was asked for.
- **Phase 3**: the atmosphere takes the body's direction, its size and color, the wind, and
  the clouds' cover, height and size as they are. The two colors of the gradient are then
  the look of a game that wants no atmosphere, or go away. The height the air is measured
  from, its thickness and the fog are new settings.
- **Recordings and servers** hold the settings of each tick. The drift does not follow from
  them exactly, so who must show the same clouds needs it too: a recording keeps it, and a
  server sends one now and then (their milestones).
- **Dimensions:** settings belong to the world of the tick, so each can have its own sky. A
  view through a portal needs two at once: the renderer takes the sky as data of the
  `Scene`, not as state of its own. The same holds for the two eyes of a headset.
- Clouds are painted behind every block, so from above the layer they do not hide the
  ground. The volumetric ones of phase 3 will.

## Alternatives considered

- **A field of `Frame`:** smooth at any frame rate without gliding, but it breaks every built
  module and leaves out servers, recordings and sliders.
- **An import of its own, `set_sky`, with a struct:** real types for colors and kinds, but the
  sliders would be the game's parameters, 15 of 32 being used by the sandbox already, a mod
  could not change the clouds alone, and each new field would need another import.
- **Gliding every setting:** one rule, but the mixer smooths its own, and half a save interval
  means nothing.
- **A choice as a new kind of setting (none, sun, black hole):** clearer on the panel, but the
  API, the panel and the layer of what the player holds all gain a kind for one value.
- **The clouds' drift as state of the simulation:** the same for everyone, but then the
  player's slider of the wind must not move them (ADR 0038).
