# `sunrise-chunky` Master Plan

Execution plan for pop4959/Chunky parity in transport-agnostic Rust, for
Sunrise's `/pregen` and any Rust Minecraft server that can generate a chunk on
demand. Upstream oracle: `/tmp/upstream-chunky` (pop4959/Chunky master, cloned
2026-12-09). Feature list and evidence: `PARITY_LEDGER.toml`.

## Goal and non-goals

**Goal.** One crate that owns the pre-generation *selection and scheduling*:
shape geometry, deterministic chunk ordering, chunk counts, a tick-budgeted
task with pause/continue/cancel, progress, rate, ETA, and a persistence
snapshot. The host feeds the selection in through `/chunky` command lines and
generates the batches the task returns.

**Non-goals.** No world, level, region-file or NBT access. No threads: the host
polls once per tick. No messaging layer, no permission system, no
`/chunky confirm` pending-action queue. Region trimming is a plan, not a file
rewrite. The CSV/world/region patterns are host-supplied chunk lists, so their
names are rejected rather than silently aliased.

## Architecture

- `src/selection.rs` — block-to-chunk conversion, radius rounding, validation,
  and the `Selection -> Area` bridge.
- `src/shape.rs` — the nine shapes (square, rectangle, circle, ellipse,
  diamond, star, triangle, pentagon, hexagon plus the oval alias), the five
  geometric patterns (loop, concentric, spiral, ring, strip), the filtered
  iterators, the deterministic resume index, and counts.
- `src/task.rs` — `GenerationTask`, `poll(now, budget)`, lifecycle, rate meter,
  progress and `TaskSnapshot`.
- `src/engine.rs` — `ChunkyEngine`: one selection, one task, trim plan,
  snapshot/restore.
- `src/sdk_plugin.rs` — SDK binding: tick scheduler, commands, and atomic
  `task.json` persistence under the plugin data directory.
- `src/command/{parse,router}.rs` — positional grammar, length suffixes, the
  `/chunky` subcommands and their replies.
- `src/format.rs` — percent, duration, rate and number formatting.

## Semantics decisions

1. **Chunk-space geometry.** Chunky evaluates shapes in block space at chunk
   centres with a radius of `(2r + 1) * 8` blocks, which is chunk radius
   `r + 0.5` for the curved shapes. The crate models that directly; the eight
   counts in `chunky_shape_counts_match_upstream` are Chunky's own `ShapeTest`
   values.
2. **Filtered iteration.** Chunky iterates the bounding box and filters inside
   `GenerationTask`, so filtered chunks still advance progress. Here the
   iterator yields only selected chunks, so `count` and progress describe the
   work that will actually run.
3. **Pattern only orders.** Chunky's loop iterator uses a rectangular box even
   for the square shape, so the pattern can drop chunks when radii differ. Here
   the bounding box comes from the shape and every pattern yields the same set.
4. **Spiral = concentric order.** Upstream's two state machines emit the same
   sequence; both use `RingIter` rather than duplicating it.
5. **Resume index.** The index is the number of emitted chunks, not the
   bounding-box index. `iter_from` replays the order, which is linear but
   identical for every pattern and every tick schedule.
6. **One task.** Sunrise's `/pregen` exposes one task; Chunky's per-world map
   is not reproduced. The snapshot carries the world and selection so the host
   can key it if it ever needs more.
7. **Restore is paused.** A running snapshot always restores paused; a server
   restart must not silently resume generation. The SDK plugin writes the
   snapshot atomically to `task.json` under `ctx.data_dir()` and restores it on
   enable.

## Waves

1. Selection and validation.
2. Shapes, patterns, counts and resume.
3. Tick-budgeted task, progress, rate, snapshot/restore.
4. `/chunky` grammar, router, replies, engine.
5. Remaining shapes and patterns (pentagon, hexagon, oval alias, ring, strip)
   and SDK data-directory persistence.

## Verification

```bash
CARGO_TARGET_DIR=/srv/build/t3-target/chunky cargo test
CARGO_TARGET_DIR=/srv/build/t3-target/chunky cargo clippy --all-targets -- -D warnings
cargo fmt -- --check
```
