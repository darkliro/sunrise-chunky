//! Shapes, ordering patterns and chunk iteration.
//!
//! Chunky evaluates its shapes in block space at chunk centres; the same set of
//! chunks is obtained in chunk space with an effective radius of
//! `radius_chunks + 0.5` for the curved shapes. `chunky_shape_counts_match_upstream`
//! pins the resulting counts to Chunky's own `ShapeTest`.
//!
//! Iteration yields only chunks inside the shape. Chunky iterates the bounding
//! box and filters in `GenerationTask`; yielding the filtered set here keeps the
//! task's progress denominator equal to the work it actually schedules.

use core::fmt;
use core::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::{ChunkPos, Error, Result};

/// The shapes `/chunky shape` accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShapeKind {
    Square,
    Circle,
    Ellipse,
    Rectangle,
    Diamond,
    Star,
    Triangle,
}

impl ShapeKind {
    /// Every supported shape, in the order the command lists them.
    pub const ALL: [Self; 7] = [
        Self::Square,
        Self::Circle,
        Self::Ellipse,
        Self::Rectangle,
        Self::Diamond,
        Self::Star,
        Self::Triangle,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Square => "square",
            Self::Circle => "circle",
            Self::Ellipse => "ellipse",
            Self::Rectangle => "rectangle",
            Self::Diamond => "diamond",
            Self::Star => "star",
            Self::Triangle => "triangle",
        }
    }

    /// Whether the shape uses both radii. Chunky's square ignores `radiusZ`;
    /// its rectangle and ellipse use both.
    pub const fn is_rectangular(self) -> bool {
        matches!(self, Self::Rectangle | Self::Ellipse)
    }
}

impl fmt::Display for ShapeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ShapeKind {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        let normalised = value.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|shape| shape.as_str() == normalised)
            .ok_or(Error::UnknownShape(value.to_owned()))
    }
}

/// The chunk ordering patterns `/chunky pattern` accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatternKind {
    /// Bounding box column by column, north to south within a column.
    Loop,
    /// Rings of growing Chebyshev distance from the centre.
    Concentric,
    /// Spiral from the centre outwards. Upstream's state machine produces the
    /// same sequence as `Concentric`; both share [`RingIter`].
    Spiral,
}

impl PatternKind {
    pub const ALL: [Self; 3] = [Self::Loop, Self::Concentric, Self::Spiral];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Loop => "loop",
            Self::Concentric => "concentric",
            Self::Spiral => "spiral",
        }
    }
}

impl fmt::Display for PatternKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for PatternKind {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        let normalised = value.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|pattern| pattern.as_str() == normalised)
            .ok_or(Error::UnknownPattern(value.to_owned()))
    }
}

/// A validated, iterable pre-generation area in chunk coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    shape: ShapeKind,
    pattern: PatternKind,
    center: ChunkPos,
    radius_x: i32,
    radius_z: i32,
}

impl Area {
    pub fn new(
        shape: ShapeKind,
        pattern: PatternKind,
        center: ChunkPos,
        radius_x: i32,
        radius_z: i32,
    ) -> Result<Self> {
        if radius_x < 0 || radius_z < 0 {
            return Err(Error::InvalidArgument(
                "chunk radii cannot be negative".to_owned(),
            ));
        }
        Ok(Self {
            shape,
            pattern,
            center,
            radius_x,
            radius_z,
        })
    }

    pub const fn shape(&self) -> ShapeKind {
        self.shape
    }

    pub const fn pattern(&self) -> PatternKind {
        self.pattern
    }

    pub const fn center(&self) -> ChunkPos {
        self.center
    }

    pub const fn radius_x(&self) -> i32 {
        self.radius_x
    }

    pub const fn radius_z(&self) -> i32 {
        self.radius_z
    }

    /// Half extents of the bounding box. Square-like shapes use one radius.
    pub const fn bounds(&self) -> (i32, i32) {
        if self.shape.is_rectangular() {
            (self.radius_x, self.radius_z)
        } else {
            (self.radius_x, self.radius_x)
        }
    }

    /// Whether a chunk belongs to this area.
    pub fn contains(&self, pos: ChunkPos) -> bool {
        let dx = i64::from(pos.x) - i64::from(self.center.x);
        let dz = i64::from(pos.z) - i64::from(self.center.z);
        Geometry::new(self).contains(dx, dz)
    }

    /// Number of chunks inside the shape.
    ///
    /// Closed form for the rectangles and the diamond; per row for the curved
    /// convex shapes and the triangle; a bounding-box scan for the star, whose
    /// vertical slices are not contiguous.
    pub fn count(&self) -> u64 {
        let irx = i64::from(self.radius_x);
        let irz = i64::from(self.radius_z);
        match self.shape {
            ShapeKind::Square => {
                let side = 2 * irx + 1;
                (side * side) as u64
            }
            ShapeKind::Rectangle => ((2 * irx + 1) * (2 * irz + 1)) as u64,
            ShapeKind::Diamond => (1 + 2 * irx * (irx + 1)) as u64,
            ShapeKind::Circle => {
                let radius = irx as f64 + 0.5;
                let mut total = 0_u64;
                for dx in -irx..=irx {
                    let rem = radius * radius - (dx * dx) as f64;
                    if rem < 0.0 {
                        continue;
                    }
                    let zmax = rem.sqrt().floor() as i64;
                    let zmax = zmax.min(irx);
                    total += (2 * zmax + 1) as u64;
                }
                total
            }
            ShapeKind::Ellipse => {
                let rx = irx as f64 + 0.5;
                let rz = irz as f64 + 0.5;
                let mut total = 0_u64;
                for dx in -irx..=irx {
                    let ratio = dx as f64 / rx;
                    let rem = 1.0 - ratio * ratio;
                    if rem < 0.0 {
                        continue;
                    }
                    let zmax = (rz * rem.sqrt()).floor() as i64;
                    let zmax = zmax.min(irz);
                    total += (2 * zmax + 1) as u64;
                }
                total
            }
            ShapeKind::Triangle => {
                let radius = irx as f64 + 0.5;
                let mut total = 0_u64;
                for dx in -irx..=irx {
                    let zmin = (2.0 * dx.abs() as f64 - radius).ceil() as i64;
                    let zmin = zmin.max(-irx);
                    if zmin <= irx {
                        total += (irx - zmin + 1) as u64;
                    }
                }
                total
            }
            ShapeKind::Star => self.iter().count() as u64,
        }
    }

    /// Number of chunks in the bounding box, inside or outside the shape.
    pub fn bounding_count(&self) -> u64 {
        let (bx, bz) = self.bounds();
        let width = 2 * i64::from(bx) + 1;
        let depth = 2 * i64::from(bz) + 1;
        (width * depth) as u64
    }

    /// Chunks inside the bounding box but outside the shape: the work
    /// `/chunky trim` would delete.
    pub fn outside_count(&self) -> u64 {
        self.bounding_count().saturating_sub(self.count())
    }

    /// The area in selection order.
    pub fn iter(&self) -> ChunkIter {
        match self.pattern {
            PatternKind::Loop => ChunkIter::Loop(LoopIter::new(*self)),
            PatternKind::Concentric | PatternKind::Spiral => ChunkIter::Ring(RingIter::new(*self)),
        }
    }

    /// Resume an area at a deterministic chunk index.
    ///
    /// The index is the number of chunks already emitted by [`Self::iter`], so
    /// the same selection and index always produce the same suffix, whatever
    /// the tick timings were. Skipping is linear in `index`.
    pub fn iter_from(&self, index: u64) -> ChunkIter {
        let mut iter = self.iter();
        for _ in 0..index {
            if iter.next().is_none() {
                break;
            }
        }
        iter
    }

    /// Chunks inside the bounding box but outside the shape, in loop order.
    pub fn outside_iter(&self) -> OutsideIter {
        OutsideIter::new(*self)
    }
}

/// Shared shape maths. `rx`/`rz` are in chunks plus the half-chunk Chunky's
/// block-space boundaries effectively add.
#[derive(Debug, Clone)]
struct Geometry {
    shape: ShapeKind,
    radius_x: i32,
    radius_z: i32,
    rx: f64,
    rz: f64,
    star: Option<[[f64; 2]; 10]>,
}

impl Geometry {
    fn new(area: &Area) -> Self {
        let radius_x = area.radius_x;
        let radius_z = area.radius_z;
        let rx = f64::from(radius_x) + 0.5;
        let rz = f64::from(radius_z) + 0.5;
        let star = (area.shape == ShapeKind::Star).then(|| star_vertices(rx));
        Self {
            shape: area.shape,
            radius_x,
            radius_z,
            rx,
            rz,
            star,
        }
    }

    fn contains(&self, dx: i64, dz: i64) -> bool {
        match self.shape {
            ShapeKind::Square => dx.abs() <= i64::from(self.radius_x),
            ShapeKind::Rectangle => {
                dx.abs() <= i64::from(self.radius_x) && dz.abs() <= i64::from(self.radius_z)
            }
            ShapeKind::Diamond => dx.abs() + dz.abs() <= i64::from(self.radius_x),
            ShapeKind::Circle => {
                let dx = dx as f64;
                let dz = dz as f64;
                dx * dx + dz * dz <= self.rx * self.rx
            }
            ShapeKind::Ellipse => {
                let dx = dx as f64 / self.rx;
                let dz = dz as f64 / self.rz;
                dx * dx + dz * dz <= 1.0
            }
            ShapeKind::Triangle => {
                let dx = dx as f64;
                let dz = dz as f64;
                dz < self.rx && dz > -2.0 * dx - self.rx && dz > 2.0 * dx - self.rx
            }
            ShapeKind::Star => self
                .star
                .is_some_and(|points| point_in_polygon(dx as f64, dz as f64, &points)),
        }
    }
}

/// The ten vertices of Chunky's five-point star, outer radius `radius`.
fn star_vertices(radius: f64) -> [[f64; 2]; 10] {
    const OUTER_DEGREES: [f64; 5] = [54.0, 126.0, 198.0, 270.0, 342.0];
    let inner = radius * 18.0_f64.to_radians().sin() / 54.0_f64.to_radians().sin();
    let mut points = [[0.0_f64; 2]; 10];
    for (index, degrees) in OUTER_DEGREES.into_iter().enumerate() {
        let outer_angle = degrees.to_radians();
        let inner_angle = (degrees + 36.0).to_radians();
        points[index * 2] = [radius * outer_angle.cos(), radius * outer_angle.sin()];
        points[index * 2 + 1] = [inner * inner_angle.cos(), inner * inner_angle.sin()];
    }
    points
}

/// Even-odd ray casting, the same rule Chunky's `insideLine` sequence encodes.
fn point_in_polygon(x: f64, z: f64, points: &[[f64; 2]]) -> bool {
    let mut inside = false;
    let mut previous = points.len() - 1;
    for current in 0..points.len() {
        let [xi, zi] = points[current];
        let [xj, zj] = points[previous];
        if (zi > z) != (zj > z) && x < (xj - xi) * (z - zi) / (zj - zi) + xi {
            inside = !inside;
        }
        previous = current;
    }
    inside
}

/// The bounding-box iterator used by `loop`.
#[derive(Debug, Clone)]
pub struct LoopIter {
    geometry: Geometry,
    center: ChunkPos,
    max_x: i32,
    min_z: i32,
    max_z: i32,
    x: i32,
    z: i32,
    done: bool,
}

impl LoopIter {
    fn new(area: Area) -> Self {
        let (bx, bz) = area.bounds();
        let max_x = area.center.x + bx;
        let min_z = area.center.z - bz;
        let max_z = area.center.z + bz;
        Self {
            geometry: Geometry::new(&area),
            center: area.center,
            max_x,
            min_z,
            max_z,
            x: area.center.x - bx,
            z: min_z,
            done: false,
        }
    }
}

impl Iterator for LoopIter {
    type Item = ChunkPos;

    fn next(&mut self) -> Option<Self::Item> {
        while !self.done {
            let x = self.x;
            let z = self.z;
            if self.z < self.max_z {
                self.z += 1;
            } else {
                self.z = self.min_z;
                if self.x < self.max_x {
                    self.x += 1;
                } else {
                    self.done = true;
                }
            }
            let dx = i64::from(x) - i64::from(self.center.x);
            let dz = i64::from(z) - i64::from(self.center.z);
            if self.geometry.contains(dx, dz) {
                return Some(ChunkPos::new(x, z));
            }
        }
        None
    }
}

/// Ring-by-ring iterator. Both `concentric` and `spiral` use it because
/// Chunky's two state machines emit the identical sequence.
#[derive(Debug, Clone)]
pub struct RingIter {
    geometry: Geometry,
    center: ChunkPos,
    radius: i32,
    ring: i32,
    step: u32,
    started: bool,
    done: bool,
}

impl RingIter {
    fn new(area: Area) -> Self {
        let (bx, bz) = area.bounds();
        Self {
            geometry: Geometry::new(&area),
            center: area.center,
            radius: bx.max(bz),
            ring: 1,
            step: 0,
            started: false,
            done: false,
        }
    }
}

impl Iterator for RingIter {
    type Item = ChunkPos;

    fn next(&mut self) -> Option<Self::Item> {
        if !self.started {
            self.started = true;
            if self.geometry.contains(0, 0) {
                return Some(self.center);
            }
        }
        while !self.done {
            if self.ring > self.radius {
                self.done = true;
                return None;
            }
            let per_ring = 8 * self.ring as u32;
            if self.step >= per_ring {
                self.ring += 1;
                self.step = 0;
                continue;
            }
            let (dx, dz) = ring_offset(self.ring, self.step);
            self.step += 1;
            if self.geometry.contains(i64::from(dx), i64::from(dz)) {
                return Some(ChunkPos::new(self.center.x + dx, self.center.z + dz));
            }
        }
        None
    }
}

/// Offset of position `step` on the square ring at Chebyshev distance `ring`.
///
/// Ring order is down, left, up, right, matching Chunky's concentric iterator
/// (and therefore its spiral iterator).
fn ring_offset(ring: i32, step: u32) -> (i32, i32) {
    let side = 2 * ring;
    let side = side as u32;
    if step < side {
        (ring, ring - 1 - step as i32)
    } else if step < 2 * side {
        (ring - 1 - (step - side) as i32, -ring)
    } else if step < 3 * side {
        (-ring, -ring + 1 + (step - 2 * side) as i32)
    } else {
        (-ring + 1 + (step - 3 * side) as i32, ring)
    }
}

/// Either ordering, as returned by [`Area::iter`].
#[derive(Debug, Clone)]
pub enum ChunkIter {
    Loop(LoopIter),
    Ring(RingIter),
}

impl Iterator for ChunkIter {
    type Item = ChunkPos;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Loop(iter) => iter.next(),
            Self::Ring(iter) => iter.next(),
        }
    }
}

/// Chunks in the bounding box that the shape excludes, in loop order.
#[derive(Debug, Clone)]
pub struct OutsideIter {
    geometry: Geometry,
    center: ChunkPos,
    max_x: i32,
    min_z: i32,
    max_z: i32,
    x: i32,
    z: i32,
    done: bool,
}

impl OutsideIter {
    fn new(area: Area) -> Self {
        let (bx, bz) = area.bounds();
        Self {
            geometry: Geometry::new(&area),
            center: area.center,
            max_x: area.center.x + bx,
            min_z: area.center.z - bz,
            max_z: area.center.z + bz,
            x: area.center.x - bx,
            z: area.center.z - bz,
            done: false,
        }
    }
}

impl Iterator for OutsideIter {
    type Item = ChunkPos;

    fn next(&mut self) -> Option<Self::Item> {
        while !self.done {
            let x = self.x;
            let z = self.z;
            if self.z < self.max_z {
                self.z += 1;
            } else {
                self.z = self.min_z;
                if self.x < self.max_x {
                    self.x += 1;
                } else {
                    self.done = true;
                }
            }
            let dx = i64::from(x) - i64::from(self.center.x);
            let dz = i64::from(z) - i64::from(self.center.z);
            if !self.geometry.contains(dx, dz) {
                return Some(ChunkPos::new(x, z));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_area(shape: ShapeKind, pattern: PatternKind, rx: i32, rz: i32) -> Area {
        Area::new(shape, pattern, ChunkPos::ORIGIN, rx, rz).unwrap()
    }

    #[test]
    fn shape_names_parse_and_list_all() {
        for shape in ShapeKind::ALL {
            assert_eq!(shape.as_str().parse::<ShapeKind>().unwrap(), shape);
        }
        assert_eq!("SQUARE".parse::<ShapeKind>().unwrap(), ShapeKind::Square);
        assert!(matches!(
            "hexagon".parse::<ShapeKind>(),
            Err(Error::UnknownShape(_))
        ));
        assert_eq!(ShapeKind::ALL.len(), 7);
    }

    #[test]
    fn pattern_names_parse_and_list_all() {
        for pattern in PatternKind::ALL {
            assert_eq!(pattern.as_str().parse::<PatternKind>().unwrap(), pattern);
        }
        assert!(matches!(
            "ring".parse::<PatternKind>(),
            Err(Error::UnknownPattern(_))
        ));
    }

    #[test]
    fn chunky_shape_counts_match_upstream() {
        // pop4959/Chunky ShapeTest: centre (-500, 500), radii 1000 x 500 blocks.
        let (rx, rz) = (63, 32);
        let expected = [
            (ShapeKind::Square, 16129_u64),
            (ShapeKind::Circle, 12645),
            (ShapeKind::Triangle, 8065),
            (ShapeKind::Diamond, 8065),
            (ShapeKind::Star, 4518),
            (ShapeKind::Rectangle, 8255),
            (ShapeKind::Ellipse, 6503),
        ];
        for (shape, count) in expected {
            assert_eq!(
                make_area(shape, PatternKind::Loop, rx, rz).count(),
                count,
                "{shape}"
            );
        }
    }

    #[test]
    fn count_matches_iteration_for_every_shape() {
        for shape in ShapeKind::ALL {
            let area = make_area(shape, PatternKind::Loop, 7, 5);
            assert_eq!(area.count(), area.iter().count() as u64, "{shape}");
            let area = make_area(shape, PatternKind::Concentric, 3, 9);
            assert_eq!(area.count(), area.iter().count() as u64, "{shape}");
        }
    }

    #[test]
    fn every_shape_contains_its_centre() {
        for shape in ShapeKind::ALL {
            let area = make_area(shape, PatternKind::Loop, 4, 4);
            assert!(area.contains(ChunkPos::ORIGIN), "{shape}");
        }
    }

    #[test]
    fn circle_excludes_bounding_corner() {
        let area = make_area(ShapeKind::Circle, PatternKind::Loop, 4, 4);
        assert!(area.contains(ChunkPos::new(4, 0)));
        assert!(!area.contains(ChunkPos::new(4, 4)));
    }

    #[test]
    fn diamond_is_a_manhattan_ball() {
        let area = make_area(ShapeKind::Diamond, PatternKind::Loop, 4, 4);
        assert!(area.contains(ChunkPos::new(4, 0)));
        assert!(area.contains(ChunkPos::new(2, 2)));
        assert!(!area.contains(ChunkPos::new(3, 2)));
    }

    #[test]
    fn star_has_five_arms_and_a_notch() {
        let area = make_area(ShapeKind::Star, PatternKind::Loop, 20, 20);
        assert!(area.contains(ChunkPos::ORIGIN));
        // One arm tip at 90 degrees.
        assert!(area.contains(ChunkPos::new(0, -20)));
        // Between two arms, above the inner radius, is the concave notch.
        assert!(!area.contains(ChunkPos::new(0, 12)));
    }

    #[test]
    fn triangle_has_apex_and_base() {
        let area = make_area(ShapeKind::Triangle, PatternKind::Loop, 8, 8);
        assert!(area.contains(ChunkPos::new(0, -8)));
        assert!(area.contains(ChunkPos::new(0, 8)));
        assert!(area.contains(ChunkPos::new(-8, 8)));
        assert!(!area.contains(ChunkPos::new(-8, -8)));
    }

    #[test]
    fn loop_walks_columns_with_z_inside() {
        let area = make_area(ShapeKind::Square, PatternKind::Loop, 1, 1);
        let coords: Vec<_> = area.iter().collect();
        assert_eq!(
            coords,
            vec![
                ChunkPos::new(-1, -1),
                ChunkPos::new(-1, 0),
                ChunkPos::new(-1, 1),
                ChunkPos::new(0, -1),
                ChunkPos::new(0, 0),
                ChunkPos::new(0, 1),
                ChunkPos::new(1, -1),
                ChunkPos::new(1, 0),
                ChunkPos::new(1, 1),
            ]
        );
    }

    #[test]
    fn concentric_starts_at_centre_and_grows_outwards() {
        let area = make_area(ShapeKind::Square, PatternKind::Concentric, 1, 1);
        let coords: Vec<_> = area.iter().take(9).collect();
        assert_eq!(
            coords,
            vec![
                ChunkPos::new(0, 0),
                ChunkPos::new(1, 0),
                ChunkPos::new(1, -1),
                ChunkPos::new(0, -1),
                ChunkPos::new(-1, -1),
                ChunkPos::new(-1, 0),
                ChunkPos::new(-1, 1),
                ChunkPos::new(0, 1),
                ChunkPos::new(1, 1),
            ]
        );
    }

    #[test]
    fn spiral_matches_concentric() {
        let spiral = make_area(ShapeKind::Circle, PatternKind::Spiral, 6, 6);
        let concentric = make_area(ShapeKind::Circle, PatternKind::Concentric, 6, 6);
        let spiral: Vec<_> = spiral.iter().collect();
        let concentric: Vec<_> = concentric.iter().collect();
        assert_eq!(spiral, concentric);
    }

    #[test]
    fn ring_iterators_skip_chunks_outside_the_shape() {
        let area = make_area(ShapeKind::Circle, PatternKind::Concentric, 3, 3);
        let coords: Vec<_> = area.iter().collect();
        assert!(coords.iter().all(|pos| area.contains(*pos)));
        assert_eq!(coords.len() as u64, area.count());
    }

    #[test]
    fn pattern_does_not_change_the_selected_set() {
        let shape = ShapeKind::Ellipse;
        let mut sets = Vec::new();
        for pattern in PatternKind::ALL {
            let mut coords: Vec<_> = make_area(shape, pattern, 9, 4).iter().collect();
            coords.sort_unstable();
            sets.push(coords);
        }
        assert_eq!(sets[0], sets[1]);
        assert_eq!(sets[1], sets[2]);
    }

    #[test]
    fn resume_from_index_is_deterministic() {
        for shape in ShapeKind::ALL {
            for pattern in PatternKind::ALL {
                let area = make_area(shape, pattern, 5, 3);
                let all: Vec<_> = area.iter().collect();
                for index in [0_u64, 1, 7, all.len() as u64] {
                    let resumed: Vec<_> = area.iter_from(index).collect();
                    assert_eq!(resumed, all[index as usize..], "{shape}/{pattern}@{index}");
                }
            }
        }
    }

    #[test]
    fn resume_past_end_is_empty() {
        let area = make_area(ShapeKind::Square, PatternKind::Loop, 2, 2);
        assert_eq!(area.iter_from(1_000).count(), 0);
    }

    #[test]
    fn center_offsets_every_position() {
        let area = Area::new(
            ShapeKind::Square,
            PatternKind::Loop,
            ChunkPos::new(100, -200),
            1,
            1,
        )
        .unwrap();
        let min_x = area.iter().map(|pos| pos.x).min().unwrap();
        let min_z = area.iter().map(|pos| pos.z).min().unwrap();
        assert_eq!((min_x, min_z), (99, -201));
        assert!(area.contains(ChunkPos::new(100, -200)));
    }

    #[test]
    fn outside_iter_is_the_bounding_set_complement() {
        let area = make_area(ShapeKind::Circle, PatternKind::Loop, 4, 4);
        let outside = area.outside_iter().count() as u64;
        assert_eq!(outside, area.outside_count());
        assert_eq!(area.count() + outside, area.bounding_count());
        assert!(area.outside_iter().all(|pos| !area.contains(pos)));
    }

    #[test]
    fn square_ignores_radius_z_like_chunky() {
        let area = make_area(ShapeKind::Square, PatternKind::Loop, 3, 1);
        assert_eq!(area.bounds(), (3, 3));
        assert_eq!(area.count(), 49);
    }
}
