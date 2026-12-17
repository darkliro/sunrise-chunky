# sunrise-chunky

Chunk pre-generation for [Sunrise](https://playsunrise.net/docs/modding) servers, compatible
with [pop4959/Chunky](https://github.com/pop4959/Chunky) for selection geometry, chunk
ordering and the tick-budgeted generation task.

The crate never owns a world, a region file or a worker thread. On each tick the host asks
the task for a batch of chunk coordinates, generates them, and returns control. The engine
keeps the selection, iterator position, chunk rate and ETA.

## Clean-room provenance

Clean-room implementation: zero upstream Java code is copied, translated, linked, or
vendored. The crate is written from scratch against the Sunrise SDK and the documented
behaviour of Chunky, and aims to be compatible with that behaviour.

## What it does

- Nine Chunky shapes: square, rectangle, circle, ellipse, diamond, star, triangle, pentagon
  and hexagon.
- Five ordering patterns: loop, concentric, spiral, ring (the default) and strip.
- Radius values accept `c` (16 blocks), `r` (512) and `k` (1000) suffixes, plus `+`/`-` for
  relative changes.
- A poll-based `GenerationTask` that yields at most a fixed number of chunks per call, so
  generation never blocks a server tick.
- `/chunky trim` computes the complement of a selection and hands the host the chunks to
  delete; the crate itself never deletes region data.
- `#![forbid(unsafe_code)]`; no server dependency in the core types.

The default selection matches Chunky: `minecraft:overworld`, centre `0, 0`, radius `500`
blocks, square shape, ring pattern.

## Sunrise plugin SDK

| Item | Value |
| --- | --- |
| Plugin struct | `ChunkyPlugin` |
| Manifest name | `sunrise-chunky` |
| API version | `ApiVersion::new(7, 0)` |
| Registered service | `Arc<ChunkySdkService>` |
| Soft dependencies | none |
| Host hooks | one Folia fixed-rate task, `/chunky` command, owned chunk tickets via `ChunkWorldHost` |

The crate is built against [`sunrise-plugin-sdk`](https://github.com/darkliro/sunrise-plugin-sdk)
v8.1.2; `Cargo.toml` pins the git tag `v8.1.2` and `Cargo.lock` pins the SDK to `8.1.2`, so
no local sibling checkout is required.

```rust
use std::sync::Arc;
use sunrise_chunky::{ChunkyPlugin, ChunkySdkService};

let service = Arc::new(ChunkySdkService::new());
let plugin = ChunkyPlugin::with_service(Arc::clone(&service));
```

`ChunkyPlugin::new()` creates its own service. `with_service` lets the host keep a handle to
the same engine for direct `tick`, `dispatch`, `progress` and `shutdown` calls.

On enable, the binding adopts the plugin's owned `ChunkTicketOwner` when the host exposes a
`ChunkWorldHost`. Each chunk scheduled by a tick is held with an owned chunk ticket, bounded
by `DEFAULT_MAX_TICKETS_PER_PLUGIN`, and released on disable. Starting a task resolves the
target `WorldUuid` through `ChunkWorldHost::world_uuid` (falling back to the deterministic
`WorldUuid::for_world_id` when the host reports none) and tracks it. Every running tick
verifies the tracked UUID against the host; if the world UUID changes, the task is paused
before scheduling more chunks and `/chunky continue` refuses to resume it. Disable clears
the tracked UUIDs along with the ticket owner.

## Commands

Root command: `/chunky` (no aliases).

| Invocation | Permission | Notes |
| --- | --- | --- |
| `/chunky world <world>` | `chunky.command.world` | Set or print the target world. |
| `/chunky shape <shape>` | `chunky.command.shape` | Set or print the shape. |
| `/chunky pattern <pattern>` | `chunky.command.pattern` | Set or print the ordering pattern. |
| `/chunky center <x> <z>` | `chunky.command.center` | `centre` is accepted; no coordinates uses the player's position. |
| `/chunky radius <blocks> [z]` | `chunky.command.radius` | Two radii switch to an ellipse or rectangle automatically. |
| `/chunky start` | `chunky.command.start` | Start a task from the current selection. |
| `/chunky pause` | `chunky.command.pause` | Pause and keep the task resumable. |
| `/chunky continue` | `chunky.command.continue` | `resume` is accepted. |
| `/chunky cancel` | `chunky.command.cancel` | Drop the task without saving it. |
| `/chunky progress` | `chunky.command.progress` | `status` is accepted. |
| `/chunky trim` | `chunky.command.trim` | Count and plan deletion of the complement. |
| `/chunky quiet <seconds>` | `chunky.command.quiet` | Suppress progress output between reports. |
| `/chunky silent [off]` | `chunky.command.silent` | Toggle all task output. |

`chunky.admin` (or `*`) grants every node; console senders bypass permission checks.

## Persistence and scheduling

- The plugin registers a Folia fixed-rate task starting at tick 1 and repeating every tick.
  Each run polls the engine with a budget of **8 chunks per tick**; the host is responsible
  for generating the returned coordinates.
- On enable, `<data_dir>/task.json` is restored if present. A restored task always starts
  **paused**, so a server restart never silently resumes generation.
- The snapshot is written atomically (temporary file plus rename) after lifecycle or setting
  changes and when a task finishes, and removed when the task completes or is cancelled.
- On disable, a running task is paused and persisted. Completed and cancelled tasks leave no
  snapshot behind.

## Embedding

```rust
use sunrise_chunky::{GenerationTask, PatternKind, Selection, ShapeKind};

let selection = Selection {
    shape: ShapeKind::Circle,
    pattern: PatternKind::Concentric,
    radius_x: 1_000.0,
    radius_z: 1_000.0,
    ..Selection::default()
};

let mut task = GenerationTask::start(selection, 0)?;
loop {
    let batch = task.poll(/* now_ms */ 0, /* chunks this tick */ 8);
    for chunk in &batch.chunks {
        // generate chunk.x / chunk.z on the host
    }
    if batch.finished {
        break;
    }
}
```

## Tests

```bash
cargo test --locked
```

The suite covers the ported Chunky shape counts, command grammar, mapping-ledger integrity,
the SDK enable/disable lifecycle, and `WorldUuid` tracking with mismatch and disable
cleanup. It needs no server, world or network.

## License

[PolyForm Shield License 1.0.0](https://polyformproject.org/licenses/shield/1.0.0/), as
declared in `Cargo.toml`.
