//! `sunrise-chunky`: Chunky-compatible pre-generation for Rust Minecraft servers.
//!
//! Clean-room and compatible with [pop4959/Chunky](https://github.com/pop4959/Chunky):
//! the selection geometry, the chunk ordering patterns, and the tick-budgeted
//! generation task. The crate never owns a world, a region file or a thread:
//! the host asks the task for a batch of chunk coordinates once per tick,
//! generates them, and calls back with the next tick's budget.
//!
//! See `PARITY_LEDGER.toml`, `PARITY_AUDIT.md` and `MASTERPLAN.md` beside this
//! crate for the upstream mapping and the deliberate substitutions.
//!
//! ```
//! use sunrise_chunky::{Selection, ShapeKind, PatternKind};
//!
//! # fn main() -> Result<(), sunrise_chunky::Error> {
//! let selection = Selection {
//!     shape: ShapeKind::Square,
//!     pattern: PatternKind::Loop,
//!     radius_x: 512.0,
//!     radius_z: 512.0,
//!     ..Selection::default()
//! };
//! let area = selection.area()?;
//! assert_eq!(area.count(), 65 * 65);
//! # Ok(())
//! # }
//! ```

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};

pub mod command;
pub mod engine;
pub mod error;
pub mod format;
pub mod sdk_plugin;
pub mod selection;
pub mod shape;
pub mod task;

pub use error::{Error, Result};
pub use sdk_plugin::ChunkyPlugin;
pub use selection::Selection;
pub use shape::{Area, ChunkIter, DEFAULT_PATTERN_WIDTH, PatternKind, RingOptions, ShapeKind};
pub use task::{GenerationTask, PollOutcome, Progress, TaskSnapshot, TaskState};

/// Blocks along one chunk axis in every Minecraft world format.
pub const BLOCKS_PER_CHUNK: i32 = 16;

/// The largest absolute block coordinate a vanilla world accepts.
pub const WORLD_LIMIT: f64 = 30_000_000.0;

/// An integer chunk coordinate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ChunkPos {
    pub x: i32,
    pub z: i32,
}

impl ChunkPos {
    pub const ORIGIN: Self = Self { x: 0, z: 0 };

    pub const fn new(x: i32, z: i32) -> Self {
        Self { x, z }
    }

    /// The block coordinate of this chunk's centre.
    pub const fn block_center(self) -> (i32, i32) {
        (
            self.x * BLOCKS_PER_CHUNK + BLOCKS_PER_CHUNK / 2,
            self.z * BLOCKS_PER_CHUNK + BLOCKS_PER_CHUNK / 2,
        )
    }
}

impl core::fmt::Display for ChunkPos {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}, {}", self.x, self.z)
    }
}
