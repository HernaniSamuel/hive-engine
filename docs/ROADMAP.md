# HIVE roadmap

Small milestones, each with a clear "done". One milestone at a time, in order
within a phase. When a milestone is done: tick it, and delete its plan from
[`plans/`](plans/) (git keeps the history).

Each milestone must also pass the quality gate in [`../CLAUDE.md`](../CLAUDE.md),
including the web build.

## Phase 0 — Foundation

- [ ] **M0 Window.** Workspace with `hive`, `hive-platform`, `hive-render`, `examples/sandbox`. A window cleared to a color with wgpu. *Done:* runs on desktop and in a browser.
- [ ] **M1 Diagnostics.** `hive-diagnostics`, quality-settings pattern. *Done:* on-screen FPS, frame time, and time per named scope.
- [ ] **M2 Camera.** Fly camera and one cube. *Done:* move and look around a lit cube, desktop and web.

## Phase 1 — Skeleton (every module works, basic version)

- [ ] **M3 Chunk.** `hive-world`: coordinate newtypes, block registry, 32³ chunk. *Done:* unit tests for get/set and coordinate conversion.
- [ ] **M4 Mesher.** `hive-mesh`: `Mesher` trait, naive implementation, benchmark. *Done:* benchmark reports time per chunk.
- [ ] **M5 Textured chunk.** `hive-assets`, texture array. *Done:* one chunk rendered with block textures.
- [ ] **M6 Terrain.** `hive-worldgen`: noise terrain, many chunks. *Done:* a hilly landscape you can fly over.
- [ ] **M7 Streaming.** `hive-jobs`: chunks load and unload around the camera. *Done:* endless flight with no frame spikes above budget.
- [ ] **M8 Editing.** `hive-physics` raycast: break and place blocks. *Done:* edited chunk remeshes within one frame.
- [ ] **M9 Player.** AABB collision, gravity, walking. *Done:* walk on terrain without falling through.
- [ ] **M10 Sound.** `hive-audio`: footsteps, block break. *Done:* positional sound, desktop and web.
- [ ] **M11 Saves.** `hive-persistence`. *Done:* edits survive a restart.

## Phase 2 — Performance (any order; one module per milestone)

Each item starts by recording the current metric, and is done when the new
number beats it.

- Face culling, then binary greedy meshing
- Packed vertex format (one `u32` per vertex)
- Frustum culling
- Palette-compressed chunk storage
- Multi-draw indirect rendering
- Level of detail for distant chunks

## Phase 3 — Graphics (roughly in this order)

- Deferred rendering, PBR materials
- Render graph (contract 3)
- Sun shadows
- Block light and skylight propagation (`hive-lighting`)
- Sky and atmosphere, fog
- World as a GPU voxel structure
- Ray-traced shadows and AO through voxels
- Global illumination with temporal accumulation and denoising
- Temporal anti-aliasing, upscaling
- Water: reflection, refraction, waves
- Volumetric clouds and light shafts

Later phases (networking, modding, tools) are added when phase 1 is done.
