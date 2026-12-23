# 0023. A game's edits are meshed in the frame that shows them

Status: Accepted
Date: 2026-12-23

## Context

In a streamed world every chunk is meshed by a job (ADRs 0020, 0021), so an
edit shows some frames later, behind whatever is queued. M8 asks for a broken
block to disappear within one frame. ADR 0020 has no priorities, and a job's
finishing time is not known. A block on a chunk's border also changes the
neighbour's faces: if the two meshes arrive in different frames, one can see
through the ground in between.

A mesh is rebuilt when the version of the chunk or of a face neighbour changes
(ADRs 0013, 0014). The version is one per chunk, so an edit in the middle of a
chunk also rebuilds its six neighbours, whose meshes come out the same.

Culling meshing takes 0.27 ms for a terrain chunk and 1.0 ms for the worst
measured (`cargo bench -p hive-mesh`, development machine).

## Decision

**Chunks a game's write put out of date are meshed on the frame's thread,
before the frame is drawn**, at most 8 a frame, nearest first. The rest are
submitted as jobs; if the world changes again before a job is done, a later
frame may mesh its chunk this way instead. A chunk that streaming brought and
that is not yet drawn goes to the jobs, even beside an edited one, unless the
game wrote to it since it arrived.

The two are told apart by version. The stream can say, for any loaded chunk,
the world's version when it arrived; a change above it can only be the game's.
It is asked per chunk: that today's streaming keeps one number for a whole
column is its own detail, which M8b can change.

**Each chunk also has a version per border.** `Chunk::border_version(Face)` is
the version of the last change to the layer of blocks touching that face; a
chunk replaced or restored whole takes the new version on all six. A mesh
depends on its chunk's version and on the facing border's version of each
neighbour, which replaces ADR 0014's "when its version or one of its
neighbours' versions changes"; the rest of ADR 0014 stands. A block then puts
at most 4 chunks out of date: its own and, in a corner, three neighbours.
`Face` moves from `hive-mesh` to `hive-world` for it.

## Consequences

- A single edit is drawn whole, its neighbours included, by the first frame
  after its tick. It costs that frame 1 to 4 meshes: about 0.3 to 1.1 ms on
  terrain, 4 ms at worst.
- The limit bounds a frame at about 8 ms, measured on the development machine;
  a slower one, or the web, pays more. An edit of more than 8 chunks (an
  explosion) finishes over some frames, with gaps at the borders possible
  meanwhile.
- Fewer meshes in every world: an edit away from the borders rebuilds one
  chunk instead of seven.
- A chunk grows by 48 bytes, beside 64 KiB of blocks.
- Lighting (phase 3) spreads an edit over more chunks and will have to revisit
  the limit; per-vertex ambient occlusion also needs the diagonal neighbours,
  as ADR 0014 says.
- ADR 0004's rule 4 is still met per chunk. Meshing does not need events for
  single blocks, so they stay deferred to replication (ADR 0013).

## Alternatives considered

- **Priority jobs:** the frame never waits, but nothing promises the same
  frame, the web runs jobs after drawing, and ADR 0020 would change.
- **Waiting for the edit's job:** the same cost to the frame, plus the wait for
  a free worker.
- **No limit:** simple, but one large edit freezes the picture.
- **Keeping one version per chunk:** no change to `hive-world`, but every edit
  costs seven meshes, near 2 ms on terrain and 7 ms at worst.
- **A list of edited chunks kept by the world:** someone must clear it, and
  several ticks can run in one frame, or none.
