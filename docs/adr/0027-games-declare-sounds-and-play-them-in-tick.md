# 0027. Games declare sounds and play them in `tick`

Status: Accepted
Date: 2026-12-23

## Context

M10a brings sound. The engine ships no content (ADR 0012), so sounds are the
game's and must reach the engine the way textures do (ADR 0016). ADR 0012 also
leaves which sound a block makes to the game. What starts a sound (a step, a
broken block) is decided by the simulation, which ADR 0004 keeps apart from
presentation, and ADR 0013 left open how a tick gives the engine anything besides
changed blocks.

## Decision

**A game declares each sound in `Game::init`** with `Setup::sound(&SoundDef)`: a
name (`namespace:name`, a kind of content with its own names, the `hive`
namespace reserved) and the bytes of a WAV file, 16-bit PCM and mono. It gets a
`SoundId`. The macro `hive::sound!(name, path)` embeds the file. `Setup` checks
names and count; `hive-assets` decodes the files when the client starts, and one
that cannot be used stops the program with an error naming it. A headless build
keeps the bytes and never looks at them.

**A game plays a sound in `tick`** with `World::play_sound(&SoundPlay)`: the
sound, a position in the world, a volume and a pitch. The call only records the
request; no `tick` signature changes. Whoever runs the loop takes the requests from
the `Runner`, not the game from its `World`: the client does after the frame's ticks,
and plays each once. Nothing comes back to the game: no handle, and the
simulation never learns whether or how a sound was heard.

**The engine decides how it is heard**, from the camera of the `Frame`: panning,
distance, muffling behind blocks and reverb. A game sets none of it.

## Consequences

- The same path serves desktop, web, a module at M12, and a server that sends the
  requests to its clients (phase 4).
- A sound starts up to a tick and a frame after the input that caused it.
- The requests wait in the world, at most 256; more are dropped, which is no
  error. So a server that
  never takes them does not grow.
- Without a handle, a sound cannot be stopped, moved or looped. Music, ambience
  and engines of vehicles need that, and add it in a later ADR.
- WAV is large: 64 KB, the limit of a plain file (ADR 0017), hold 0.74 s at
  44.1 kHz. Long sounds will need a compressed format, one more thing to decode
  behind the same `SoundDef`.
- **Larger worlds:** positions are `Vec3`, as in the rest of the API (ADR 0010),
  and are used only relative to the camera, so positions with a chunk part change
  the entry point alone.
- **Portals:** a request belongs to the world it was made in. Hearing through a
  portal is a question for whoever draws through it.

## Alternatives considered

- **A third parameter of `tick` for outputs:** keeps the world to blocks, but
  every game changes signature for one kind of output. Rays, boxes and streaming
  already go through `World`.
- **Sounds in `Frame`, filled by `present`:** `present` runs any number of times
  per tick and cannot change state, so a game could not tell what it already
  played.
- **Sounds as a property of a block, played by the engine:** less code in a game,
  but it makes a game rule an engine property (ADR 0012).
- **Ogg Vorbis:** about ten times smaller, but the small pure-Rust decoder
  (`lewton`) has had no release since 2021, for files that are small anyway.
