# 0011. Reference images are small plain PNGs in the repository

Status: Accepted
Date: 2026-12-20

## Context

From M2, tests compare rendered pictures with approved reference images in
`tests/golden/` (CLAUDE.md, "Seeing the result"). CLAUDE.md also says binary
assets are decided at M5, with Git LFS from the first asset and never plain
binaries in history; the roadmap's M5 names reference images too. M2 needs
its first reference image before M5. The repository has no remote yet, and
every machine that runs the quality gate (the owner's, the agents', later
CI) would need `git-lfs` installed for the tests to find real images instead
of LFS pointer files.

A reference image is small by design: about 320×180, one per visual
feature, never one per milestone. A rendered voxel scene of mostly flat
shades compresses to a few kilobytes as PNG.

## Decision

Reference images are committed as **plain PNG files** in `tests/golden/`,
outside Git LFS, under three limits: about 320×180 pixels, at most 50 KB
each, and one per visual feature. A test whose picture differs beyond its
tolerance, or that finds no reference, writes `<name>.new.png` beside it
(ignored by Git) and fails; only the owner accepts it, by looking at it and
moving it over the old one (CLAUDE.md). Git LFS, decided at M5, covers game
assets (textures, sounds, models), not reference images.

## Consequences

- The gate runs on any machine with Git alone; a clone has real images.
- History grows by a few kilobytes per accepted image change. If that ever
  matters (hundreds of images, frequent changes), a new ADR moves them to
  LFS.
- A reference image over 50 KB is a sign that the scene is too large or too
  detailed for one feature; the fix is a smaller scene, not an exception.

## Alternatives considered

- **Git LFS from M2:** consistent with the asset rule, but every machine
  that runs the gate needs `git-lfs`, and LFS needs remote support, for
  files of a few kilobytes.
- **Store a hash of the picture instead of the picture:** nothing binary in
  history, but GPUs and software adapters differ by a count here and there,
  so only a tolerance comparison works, and a hash cannot show what changed.
- **Keep reference images outside the repository (CI artifacts):** the
  approved picture would not travel with the code that draws it, so `git
  bisect` could not use it.
