# 0004. Single player is a local server

Status: Accepted
Date: 2026-12-19

## Context

Multiplayer comes after the graphics phase, but the choices that make it
possible are made much earlier: how the main loop runs, how input changes the
world, how blocks are named, how terrain is generated, how data is saved.
Engines that start with game logic called straight from input and rendering
have had to restructure everything to add a server later.

Browsers cannot open raw TCP or UDP sockets: only WebSocket and WebTransport.

## Decision

The engine is built so that single player is a server and a client in one
process, even before any network code exists:

1. **Authoritative simulation.** The simulation (world, game logic, physics)
   owns the game state. In multiplayer it runs on the server; clients send
   input and receive changes.
2. **Fixed tick, separate from frames.** The simulation advances in fixed
   ticks (rate decided at M0), independent of the frame rate. Presentation
   (rendering, audio) reads the state and interpolates between ticks; it
   never changes it.
3. **Input as commands.** Input never changes the world directly: it becomes
   commands, which the simulation applies on a tick. Over a network, the
   same commands arrive from clients.
4. **Changes as events.** Every world change is observable as an event
   (contract 1), which is what replication will send.
5. **Named content.** Blocks and other registered content have text names
   (`hive:stone`); numeric ids are assigned at run time, and the name→id
   table travels with saves and is sent to clients when they connect.
6. **Deterministic generation.** The same seed gives the same terrain on
   every platform, native and web, so clients generate terrain themselves
   and only player changes travel. Generation therefore uses no math whose
   result differs between platforms (library `sin`, `exp`, `pow` on floats)
   and no iteration over randomly ordered collections (the default
   `HashMap`).
7. **Explicit encoding.** Data written to disk or network is encoded field by
   field, little-endian, with a version, never as raw memory of a struct.
8. **Pure physics.** Movement and collision are a function of state and
   input, so client and server run the same code (needed for client-side
   prediction).
9. **Headless simulation.** The simulation and its loop build and run
   without a window or a GPU, so a dedicated server is possible.

Settled by the multiplayer phase's plans: the protocol, the transports
(WebSocket or WebTransport on the web), prediction and reconciliation,
interest management, and anti-cheat.

## Consequences

- Multiplayer becomes added code, not a restructure.
- Hot reload (ADR 0003) and saves benefit from the same discipline: state is
  explicit, serializable, and changed only by commands.
- Single player pays a small cost: one tick of delay between input and its
  effect, hidden by interpolation and, later, prediction.
- Deterministic generation constrains worldgen code (own noise and math,
  fixed-order collections), and needs a test comparing native and web.
- The main loop must be designed for two clocks (ticks and frames) from M0.

## Alternatives considered

- **Single player calls game logic directly; add a server later:** simplest
  at first, but adding the server later means reworking every system that
  changes the world.
- **Lockstep (every peer simulates everything from shared inputs):** little
  bandwidth, but requires bit-exact determinism of the whole simulation on
  every platform, and one slow peer stalls all of them.
- **Servers send terrain instead of generating it on clients:** frees
  worldgen from determinism, but costs far more bandwidth per player.
