# `sunrise-chunky` Parity Audit

Upstream oracle: `pop4959/Chunky` (GPLv3), master cloned to
`/tmp/upstream-chunky` on pc-fixe on 2026-12-09. Every claim below is backed by
a test named in `PARITY_LEDGER.toml`.

## What matches upstream exactly

- **Selection defaults**: world `minecraft:overworld`, centre `0,0`, radius
  `500` blocks, shape `square`. Pattern defaults differ (see below).
- **Chunk conversion**: `ceil(radiusBlocks / 16)` chunk radius; centre chunk by
  floor division, so negative coordinates match Minecraft's `block >> 4`.
- **Shape membership and counts**: square, rectangle, circle, ellipse, diamond,
  triangle and the five-point star. With the `ShapeTest` selection
  (centre `-500,500`, radii `1000 x 500` blocks) the crate returns
  `16129, 8255, 12645, 6503, 8065, 8065, 4518`, exactly the upstream test
  values. The star's ten-vertex polygon uses the same outer angles
  (`54..342` degrees) and even-odd inside rule.
- **Loop order**: x outer, z inner, north-to-south.
- **Concentric order**: centre, then down/left/up/right around each Chebyshev
  ring, starting at `(r, r-1)`.
- **Spiral order**: upstream's state machine produces the same sequence as
  concentric, verified against a trace of the Java fields; the crate shares
  `RingIter`.
- **Length suffixes**: `c = 16`, `r = 512`, `k = 1000`, case-insensitive, with a
  leading `+`/`-` marking a relative radius.
- **Command families and aliases**: world, shape, pattern, centre, radius,
  start, pause, continue, cancel, progress, trim, quiet, silent; `centre`,
  `status` and `resume` aliases.
- **Radius shape promotion**: equal radii give square/circle, unequal radii
  give rectangle/ellipse, and other shapes keep their kind.
- **Task lifecycle**: start, pause (freeze elapsed), resume, cancel (keep
  completed chunks), progress percent, chunks per second, ETA, quiet interval,
  silent flag, JSON snapshot and resume at the saved chunk index.

## Deliberate substitutions

| Upstream | Here | Why |
| --- | --- | --- |
| Dedicated generation thread + semaphore | Host calls `poll(now, budget)` once per tick | Sunrise's `/pregen` already batches work in the tick loop |
| Bounding-box iterator + filter in the task | Iterator yields only selected chunks | Progress counts real work; the selected set is identical |
| Per-world task map | One task per engine | Sunrise exposes one `/pregen` job |
| Task file on disk (`TaskLoader`) | `TaskSnapshot` with serde | Host owns the file and autosave interval |
| Region-file rewriting in `/chunky trim` | `TrimPlan { inside, outside }` + `OutsideIter` | The crate owns geometry, not world storage |
| `/chunky confirm` for cancel | Immediate cancel | No pending-action queue at this layer |
| Pattern default `ring` | Pattern default `loop` | `ring` is an explicit todo row |

## Progress denominator

Chunky's `percentComplete` divides by the bounding-box chunk count and includes
chunks skipped by the shape. The crate divides by the selected chunk count and
never schedules a skipped chunk. For the square shape with equal radii the two
are identical; for a circle the crate reaches 100% exactly when the circle is
generated, instead of early.

## Known gaps

- Patterns `ring`, `strip`, `csv`, `world`, `region` (todo).
- Shapes `pentagon`, `hexagon`, `oval` alias (todo).
- Region-file trim deletion and on-disk snapshot writing (platform, host-side).

## Verification

`cargo test`, `cargo clippy --all-targets -- -D warnings` and
`cargo fmt -- --check` are green on pc-fixe with
`CARGO_TARGET_DIR=/srv/build/t3-target/chunky`.
