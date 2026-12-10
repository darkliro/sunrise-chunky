//! The `/chunky` selection: world, shape, pattern, centre and radii.
//!
//! Mirrors Chunky's `Selection`. Radii are in blocks; a selection converts to
//! integer chunk radii with the same rounding Chunky uses (`ceil(blocks / 16)`)
//! and to a chunk centre with floor division, so negative coordinates behave
//! the way Minecraft's chunk maths does.

use serde::{Deserialize, Serialize};

use crate::shape::{Area, PatternKind, ShapeKind};
use crate::{BLOCKS_PER_CHUNK, ChunkPos, Error, Result, WORLD_LIMIT};

/// Default world name used until the host picks one.
pub const DEFAULT_WORLD: &str = "minecraft:overworld";

/// Default centre coordinate in blocks (Chunky's `DEFAULT_CENTER`).
pub const DEFAULT_CENTER: f64 = 0.0;

/// Default radius in blocks (Chunky's `DEFAULT_RADIUS`).
pub const DEFAULT_RADIUS: f64 = 500.0;

/// A pre-generation selection, as edited by `/chunky world|shape|center|radius|pattern`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Selection {
    pub world: String,
    pub shape: ShapeKind,
    pub pattern: PatternKind,
    pub center_x: f64,
    pub center_z: f64,
    pub radius_x: f64,
    pub radius_z: f64,
}

impl Default for Selection {
    fn default() -> Self {
        Self {
            world: DEFAULT_WORLD.to_owned(),
            shape: ShapeKind::Square,
            pattern: PatternKind::Ring,
            center_x: DEFAULT_CENTER,
            center_z: DEFAULT_CENTER,
            radius_x: DEFAULT_RADIUS,
            radius_z: DEFAULT_RADIUS,
        }
    }
}

impl Selection {
    /// The chunk containing the selection centre.
    pub fn center_chunk(&self) -> ChunkPos {
        ChunkPos::new(block_to_chunk(self.center_x), block_to_chunk(self.center_z))
    }

    /// Radius in chunks, rounded up like Chunky (`ceil(blocks / 16)`).
    pub fn radius_chunks(&self) -> (i32, i32) {
        (
            blocks_to_chunks(self.radius_x),
            blocks_to_chunks(self.radius_z),
        )
    }

    /// Validates the selection and converts it to an iterable chunk area.
    ///
    /// Rejects non-finite values, negative radii, and coordinates past the
    /// vanilla world limit instead of silently clamping them.
    pub fn area(&self) -> Result<Area> {
        for value in [self.center_x, self.center_z] {
            if !value.is_finite() {
                return Err(Error::InvalidArgument(
                    "centre must be a finite number".to_owned(),
                ));
            }
            if value.abs() > WORLD_LIMIT {
                return Err(Error::PastWorldLimit(value));
            }
        }
        for value in [self.radius_x, self.radius_z] {
            if !value.is_finite() {
                return Err(Error::InvalidArgument(
                    "radius must be a finite number".to_owned(),
                ));
            }
            if !(0.0..=WORLD_LIMIT).contains(&value) {
                return Err(Error::PastWorldLimit(value));
            }
        }

        let (radius_x, radius_z) = self.radius_chunks();
        Area::new(
            self.shape,
            self.pattern,
            self.center_chunk(),
            radius_x,
            radius_z,
        )
    }
}

/// Minecraft's `block >> 4`, for both signs.
fn block_to_chunk(block: f64) -> i32 {
    let floored = block.floor();
    let chunk = (floored as i64).div_euclid(i64::from(BLOCKS_PER_CHUNK));
    chunk.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// Chunky's `ceil(radius / 16)`.
fn blocks_to_chunks(radius: f64) -> i32 {
    let chunks = (radius / f64::from(BLOCKS_PER_CHUNK)).ceil();
    if chunks <= 0.0 {
        return 0;
    }
    chunks.min(f64::from(i32::MAX)) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_chunky() {
        let selection = Selection::default();
        assert_eq!(selection.world, DEFAULT_WORLD);
        assert_eq!(selection.shape, ShapeKind::Square);
        assert_eq!(selection.pattern, PatternKind::Ring);
        assert_eq!((selection.center_x, selection.center_z), (0.0, 0.0));
        assert_eq!((selection.radius_x, selection.radius_z), (500.0, 500.0));
    }

    #[test]
    fn center_chunk_floors_negative_coordinates() {
        let selection = Selection {
            center_x: -1.0,
            center_z: -16.0,
            ..Selection::default()
        };
        assert_eq!(selection.center_chunk(), ChunkPos::new(-1, -1));
        let selection = Selection {
            center_x: -17.0,
            center_z: 15.0,
            ..Selection::default()
        };
        assert_eq!(selection.center_chunk(), ChunkPos::new(-2, 0));
    }

    #[test]
    fn radius_chunks_round_up() {
        let selection = Selection {
            radius_x: 500.0,
            radius_z: 0.0,
            ..Selection::default()
        };
        assert_eq!(selection.radius_chunks(), (32, 0));
    }

    #[test]
    fn area_rejects_negative_radius() {
        let selection = Selection {
            radius_x: -1.0,
            ..Selection::default()
        };
        assert!(matches!(selection.area(), Err(Error::PastWorldLimit(_))));
    }

    #[test]
    fn area_rejects_past_world_limit() {
        let selection = Selection {
            center_x: WORLD_LIMIT + 1.0,
            ..Selection::default()
        };
        assert!(matches!(selection.area(), Err(Error::PastWorldLimit(_))));
        let selection = Selection {
            radius_x: f64::NAN,
            ..Selection::default()
        };
        assert!(matches!(selection.area(), Err(Error::InvalidArgument(_))));
    }

    #[test]
    fn area_uses_chunk_radius() {
        let selection = Selection {
            radius_x: 32.0 * 16.0,
            radius_z: 32.0 * 16.0,
            ..Selection::default()
        };
        let area = selection.area().unwrap();
        assert_eq!(area.radius_x(), 32);
        assert_eq!(area.count(), 65 * 65);
    }
}
