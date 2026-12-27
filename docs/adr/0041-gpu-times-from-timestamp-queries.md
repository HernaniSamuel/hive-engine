# 0041. GPU times come from timestamp queries, where the device has them

Status: Accepted
Date: 2026-12-27

## Context

The rest of phase 2 is judged by what the GPU spends, and today only the CPU is
timed. WebGPU measures a pass with timestamp queries, an optional feature
(`timestamp-query`). The renderer asks for no optional feature so far, so that
it runs wherever WebGPU does. The results arrive some frames after the frame
they measure, while a metric is recorded into the open frame (ADR 0008). Chrome
rounds the times to 100 µs, and how many browsers offer the feature by default
is not established.

## Decision

`hive-render` asks the adapter for `TIMESTAMP_QUERY` **if it offers it**, and
for nothing else optional. It writes a timestamp at the start and the end of
each pass and records the difference, in the queue's timestamp period, when it
arrives, as `gpu.<pass>`:
`gpu.scene` and `gpu.ui` today, and one for each pass of phase 3's render graph.
Nothing ever waits for a result in a window; without the feature the metrics
are simply absent.

A GPU time therefore belongs to an earlier frame than the one it is recorded in.
The panel's mean and maximum over a second do not care. The benchmark's report
gives the mean over the frames that recorded one, and leaves GPU times out of
its list of the slowest frames, where they would blame the wrong frame.

## Consequences

- Every claim of the rest of phase 2 can quote the GPU, on a device that offers
  the feature, as the development machine does.
- In Chrome a pass is measured in steps of 100 µs: good for a slow pass, useless
  for a fast one. Desktop numbers decide.
- GPU times depend on the clock the GPU chose. Runs with vsync, where it idles,
  are not comparable with the benchmark's.
- Drawing must never depend on an optional feature this way without an ADR: this
  one only observes.
- Whoever adds a pass adds its pair of timestamps.

## Alternatives considered

- **Waiting for each frame to finish on the CPU:** needs no feature, but measures
  the wait too and stalls the frame.
- **Timestamps inside passes:** finer, but native only.
- **External profilers (Nsight, RenderDoc):** far more detail, but no number on
  the panel, in the report, or for a player.
