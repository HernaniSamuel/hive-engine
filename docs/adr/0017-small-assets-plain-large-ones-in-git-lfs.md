# 0017. Small binary assets are plain files, large ones go to Git LFS

Status: Accepted
Date: 2026-12-22

## Context

M5 adds the first binary assets, the sandbox's block textures. CLAUDE.md left
the question to M5 with a leaning: "Git LFS from the first asset, never plain
binaries in history". ADR 0011 keeps reference images out of LFS, and says in
passing that LFS "covers game assets (textures, sounds, models)".

A 16×16 texture is a PNG of about 1 KB or less; the LFS pointer that would
replace it is about 130 bytes. Textures are embedded at compile time (ADR
0016), so on a machine without `git-lfs` the build would embed the pointer's
text instead of the picture, and the program would fail when it starts. Sounds
(M10) and models can be hundreds of kilobytes to megabytes, and each changed
version stays in history for good.

## Decision

A binary asset of **at most 64 KB** (65 536 bytes) is committed as a plain file. A **larger
one goes to Git LFS**, by a pattern in `.gitattributes` for its path, set up
when the first such file is needed. A test fails when a file in an `assets/`
directory of the workspace is over 64 KB and not covered by LFS; until the
first LFS pattern exists, that means any file over 64 KB. Assets live in the
`assets/` directory of the crate that uses them. This
replaces the one sentence of ADR 0011 that sends all game assets to LFS; the
rest of ADR 0011, its rules for reference images, stands, so it stays Accepted.

## Consequences

- A clone builds with Git alone, until the first large asset.
- History grows by about a kilobyte for each changed texture: a thousand
  changes are about a megabyte.
- The milestone that adds the first large asset (M10 at the earliest) sets up
  LFS, teaches the test its patterns, and makes the gate say clearly when
  `git-lfs` is missing.
- A file that grows past the limit moves to LFS from that version on; its
  older versions stay in plain history.
- CLAUDE.md's rule on binary assets changes to this one.

## Alternatives considered

- **Git LFS for every asset:** one rule, but every machine that compiles needs
  `git-lfs`, for files the size of a source comment.
- **No LFS at all:** simplest, but sounds and models would swell every clone
  for good.
- **Generate textures in code:** nothing binary in history, but nobody could
  edit a texture in a picture editor and see it reload.
