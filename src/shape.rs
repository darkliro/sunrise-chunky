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
    Pentagon,
    Hexagon,
}

impl ShapeKind {
    /// Every supported shape, in the order the command lists them.
    pub const ALL: [Self; 9] = [
        Self::Square,
        Self::Circle,
        Self::Ellipse,
        Self::Rectangle,
        Self::Diamond,
        Self::Star,
        Self::Triangle,
        Self::Pentagon,
        Self::Hexagon,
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
            Self::Pentagon => "pentagon",
            Self::Hexagon => "hexagon",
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
        if normalised == "oval" {
            return Ok(Self::Ellipse);
        }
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
    /// Square annuli of configurable width, the Chunky default.
    Ring,
    /// Bounding box in vertical strips of configurable width.
    Strip,
}

impl PatternKind {
    pub const ALL: [Self; 5] = [
        Self::Loop,
        Self::Concentric,
        Self::Spiral,
        Self::Ring,
        Self::Strip,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Loop => "loop",
            Self::Concentric => "concentric",
            Self::Spiral => "spiral",
            Self::Ring => "ring",
            Self::Strip => "strip",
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

/// Tuning for the `ring` pattern, mirroring Chunky's `chunky.ring*`
/// system properties. The defaults are Chunky's: width 64, no split, no
/// alternation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RingOptions {
    pub width: i32,
    pub split: bool,
    pub alternating: bool,
}

impl RingOptions {
    pub const fn new(width: i32, split: bool, alternating: bool) -> Self {
        Self {
            width: if width < 1 { 1 } else { width },
            split,
            alternating,
        }
    }
}

impl Default for RingOptions {
    fn default() -> Self {
        Self::new(64, false, false)
    }
}

/// Default width for `ring` and `strip`, Chunky's `64`.
pub const DEFAULT_PATTERN_WIDTH: i32 = 64;

/// A validated, iterable pre-generation area in chunk coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    shape: ShapeKind,
    pattern: PatternKind,
    center: ChunkPos,
    radius_x: i32,
    radius_z: i32,
    ring: RingOptions,
    strip_width: i32,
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
            ring: RingOptions::default(),
            strip_width: DEFAULT_PATTERN_WIDTH,
        })
    }

    /// Overrides the `ring` width, split and alternation.
    pub const fn with_ring_options(mut self, options: RingOptions) -> Self {
        self.ring = options;
        self
    }

    /// Overrides the `strip` width.
    pub const fn with_strip_width(mut self, width: i32) -> Self {
        self.strip_width = if width < 1 { 1 } else { width };
        self
    }

    pub const fn ring_options(&self) -> RingOptions {
        self.ring
    }

    pub const fn strip_width(&self) -> i32 {
        self.strip_width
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
            ShapeKind::Pentagon | ShapeKind::Hexagon => self.iter().count() as u64,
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
            PatternKind::Concentric | PatternKind::Spiral => {
                ChunkIter::Concentric(RingIter::new(*self))
            }
            PatternKind::Ring => ChunkIter::Ring(RingPatternIter::new(*self)),
            PatternKind::Strip => ChunkIter::Strip(StripIter::new(*self)),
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
    polygon: Option<Vec<[f64; 2]>>,
    convex: bool,
}

impl Geometry {
    fn new(area: &Area) -> Self {
        let radius_x = area.radius_x;
        let radius_z = area.radius_z;
        let rx = f64::from(radius_x) + 0.5;
        let rz = f64::from(radius_z) + 0.5;
        let (polygon, convex) = match area.shape {
            ShapeKind::Star => (Some(star_vertices(rx)), false),
            ShapeKind::Pentagon => (
                Some(polygon_vertices(rx, &[54.0, 126.0, 198.0, 270.0, 342.0])),
                true,
            ),
            ShapeKind::Hexagon => (
                Some(polygon_vertices(
                    rx,
                    &[60.0, 120.0, 180.0, 240.0, 300.0, 360.0],
                )),
                true,
            ),
            _ => (None, false),
        };
        Self {
            shape: area.shape,
            radius_x,
            radius_z,
            rx,
            rz,
            polygon,
            convex,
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
                .polygon
                .as_deref()
                .is_some_and(|points| point_in_polygon(dx as f64, dz as f64, points)),
            ShapeKind::Pentagon | ShapeKind::Hexagon => self
                .polygon
                .as_deref()
                .is_some_and(|points| self.convex && inside_convex(dx as f64, dz as f64, points)),
        }
    }
}

/// The vertices of a regular polygon at `radius`, one per angle in degrees.
fn polygon_vertices(radius: f64, degrees: &[f64]) -> Vec<[f64; 2]> {
    degrees
        .iter()
        .map(|degrees| {
            let angle = degrees.to_radians();
            [radius * angle.cos(), radius * angle.sin()]
        })
        .collect()
}

/// Chunky's `insideLine` half-plane test applied to every polygon edge.
fn inside_convex(x: f64, z: f64, points: &[[f64; 2]]) -> bool {
    (0..points.len()).all(|index| {
        let [ax, az] = points[index];
        let [bx, bz] = points[(index + 1) % points.len()];
        (bx - ax) * (z - az) > (bz - az) * (x - ax)
    })
}

/// The ten vertices of Chunky's five-point star, outer radius `radius`.
fn star_vertices(radius: f64) -> Vec<[f64; 2]> {
    const OUTER_DEGREES: [f64; 5] = [54.0, 126.0, 198.0, 270.0, 342.0];
    let inner = radius * 18.0_f64.to_radians().sin() / 54.0_f64.to_radians().sin();
    let mut points = Vec::with_capacity(10);
    for degrees in OUTER_DEGREES {
        let outer_angle = degrees.to_radians();
        let inner_angle = (degrees + 36.0).to_radians();
        points.push([radius * outer_angle.cos(), radius * outer_angle.sin()]);
        points.push([inner * inner_angle.cos(), inner * inner_angle.sin()]);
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

/// `ring` ordering: square annuli of growing width from the centre.
///
/// Port of Chunky's `RingChunkIterator`; the default width is 64 chunks, which
/// matches its `chunky.ringWidth` default. Positions outside the shape are
/// skipped, keeping the selected set independent of the pattern.
#[derive(Debug, Clone)]
pub struct RingPatternIter {
    geometry: Geometry,
    center: ChunkPos,
    radius: i32,
    ring: i32,
    options: RingOptions,
    progress: Option<RingProgress>,
    done: bool,
}

impl RingPatternIter {
    fn new(area: Area) -> Self {
        let (bx, bz) = area.bounds();
        Self {
            geometry: Geometry::new(&area),
            center: area.center,
            radius: bx.max(bz),
            ring: 0,
            options: area.ring,
            progress: None,
            done: false,
        }
    }

    fn next_progress(&mut self) -> Option<RingProgress> {
        let center_radius = (self.options.width - 1) / 2;
        let inner = if self.ring == 0 {
            -1
        } else {
            center_radius + (self.ring - 1) * self.options.width
        };
        if inner >= self.radius {
            self.done = true;
            return None;
        }
        let outer = (center_radius + self.ring * self.options.width).min(self.radius);
        let progress = RingProgress::new(self.ring, inner, outer, self.options);
        self.ring += 1;
        Some(progress)
    }
}

impl Iterator for RingPatternIter {
    type Item = ChunkPos;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let progress = match self.progress.as_mut() {
                Some(progress) => progress,
                None if self.done => return None,
                None => {
                    self.progress = self.next_progress();
                    self.progress.as_ref()?;
                    continue;
                }
            };
            while let Some((dx, dz)) = progress.next_offset() {
                if self.geometry.contains(i64::from(dx), i64::from(dz)) {
                    return Some(ChunkPos::new(self.center.x + dx, self.center.z + dz));
                }
            }
            self.progress = None;
        }
    }
}

/// One square annulus of the `ring` pattern.
#[derive(Debug, Clone)]
struct RingProgress {
    split: bool,
    alternate: bool,
    inner: i32,
    outer: i32,
    length: i64,
    side: i64,
    first_side_chunks: i64,
    total: i64,
    current: i64,
}

impl RingProgress {
    fn new(ring: i32, inner: i32, outer: i32, options: RingOptions) -> Self {
        let side = 2 * i64::from(outer) + 1;
        let length = i64::from(outer - inner);
        let inner_side = if inner < 0 {
            0
        } else {
            2 * i64::from(inner) + 1
        };
        Self {
            split: options.split,
            alternate: options.alternating && ring % 2 == 1,
            inner,
            outer,
            length,
            side,
            first_side_chunks: side * length,
            total: side * side - inner_side * inner_side,
            current: 0,
        }
    }

    fn next_offset(&mut self) -> Option<(i32, i32)> {
        if self.current >= self.total {
            return None;
        }
        let current = self.current;
        let (dx, dz) = if self.inner < 0 {
            (
                (current % self.side - i64::from(self.outer)) as i32,
                (current / self.side - i64::from(self.outer)) as i32,
            )
        } else {
            let mirrored = if self.split {
                current % 2 != 0
            } else {
                current >= self.total / 2
            };
            let step = if self.split {
                current / 2
            } else if mirrored {
                current - self.total / 2
            } else {
                current
            };
            let sign = if mirrored { -1 } else { 1 };
            if step < self.first_side_chunks {
                (
                    sign * ((step / self.length) as i32 - self.outer),
                    sign * (-self.inner - 1 - (step % self.length) as i32),
                )
            } else {
                let turn = step - self.first_side_chunks;
                (
                    sign * (self.inner + 1 + (turn % self.length) as i32),
                    sign * ((turn / self.length) as i32 - self.inner),
                )
            }
        };
        self.current += 1;
        if self.alternate {
            Some((dz, dx))
        } else {
            Some((dx, dz))
        }
    }
}

/// `strip` ordering: the bounding box in vertical strips of configurable width.
///
/// Port of Chunky's `StripChunkIterator`, default width 64 chunks.
#[derive(Debug, Clone)]
pub struct StripIter {
    geometry: Geometry,
    center: ChunkPos,
    width: i32,
    min_x: i32,
    min_z: i32,
    size_x: i64,
    size_z: i64,
    total: i64,
    current: i64,
}

impl StripIter {
    fn new(area: Area) -> Self {
        let (bx, bz) = area.bounds();
        let size_x = 2 * i64::from(bx) + 1;
        let size_z = 2 * i64::from(bz) + 1;
        Self {
            geometry: Geometry::new(&area),
            center: area.center,
            width: area.strip_width,
            min_x: area.center.x - bx,
            min_z: area.center.z - bz,
            size_x,
            size_z,
            total: size_x * size_z,
            current: 0,
        }
    }
}

impl Iterator for StripIter {
    type Item = ChunkPos;

    fn next(&mut self) -> Option<Self::Item> {
        while self.current < self.total {
            let strip_size = i64::from(self.width) * self.size_z;
            let strip_x = self.current / strip_size * i64::from(self.width);
            let offset = self.current % strip_size;
            let current_width = i64::from(self.width).min(self.size_x - strip_x);
            let x = i64::from(self.min_x) + strip_x + offset % current_width;
            let z = i64::from(self.min_z) + offset / current_width;
            self.current += 1;
            let dx = x - i64::from(self.center.x);
            let dz = z - i64::from(self.center.z);
            if self.geometry.contains(dx, dz) {
                return Some(ChunkPos::new(x as i32, z as i32));
            }
        }
        None
    }
}

/// Either ordering, as returned by [`Area::iter`].
#[derive(Debug, Clone)]
pub enum ChunkIter {
    Loop(LoopIter),
    Concentric(RingIter),
    Ring(RingPatternIter),
    Strip(StripIter),
}

impl Iterator for ChunkIter {
    type Item = ChunkPos;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Loop(iter) => iter.next(),
            Self::Concentric(iter) => iter.next(),
            Self::Ring(iter) => iter.next(),
            Self::Strip(iter) => iter.next(),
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
        assert_eq!("hexagon".parse::<ShapeKind>().unwrap(), ShapeKind::Hexagon);
        assert_eq!(
            "pentagon".parse::<ShapeKind>().unwrap(),
            ShapeKind::Pentagon
        );
        assert_eq!("oval".parse::<ShapeKind>().unwrap(), ShapeKind::Ellipse);
        assert!(matches!(
            "octagon".parse::<ShapeKind>(),
            Err(Error::UnknownShape(_))
        ));
        assert_eq!(ShapeKind::ALL.len(), 9);
    }

    #[test]
    fn pattern_names_parse_and_list_all() {
        for pattern in PatternKind::ALL {
            assert_eq!(pattern.as_str().parse::<PatternKind>().unwrap(), pattern);
        }
        assert_eq!("ring".parse::<PatternKind>().unwrap(), PatternKind::Ring);
        assert_eq!("strip".parse::<PatternKind>().unwrap(), PatternKind::Strip);
        assert!(matches!(
            "csv".parse::<PatternKind>(),
            Err(Error::UnknownPattern(_))
        ));
        assert_eq!(PatternKind::ALL.len(), 5);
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
            (ShapeKind::Pentagon, 9593),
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
    fn pentagon_and_hexagon_are_polygons_with_a_flat_base() {
        let pentagon = make_area(ShapeKind::Pentagon, PatternKind::Loop, 8, 8);
        assert!(pentagon.contains(ChunkPos::ORIGIN));
        assert!(pentagon.contains(ChunkPos::new(0, -8)));
        assert!(!pentagon.contains(ChunkPos::new(0, 8)));

        let hexagon = make_area(ShapeKind::Hexagon, PatternKind::Loop, 8, 8);
        assert!(hexagon.contains(ChunkPos::ORIGIN));
        assert!(hexagon.contains(ChunkPos::new(8, 0)));
        assert!(hexagon.contains(ChunkPos::new(-8, 0)));
        assert!(!hexagon.contains(ChunkPos::new(8, 8)));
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
    fn ring_groups_the_bounding_box_into_annuli() {
        let area = make_area(ShapeKind::Square, PatternKind::Ring, 3, 3)
            .with_ring_options(RingOptions::new(3, false, false));
        let coords: Vec<_> = area.iter().take(9).collect();
        assert_eq!(
            coords,
            vec![
                ChunkPos::new(-1, -1),
                ChunkPos::new(0, -1),
                ChunkPos::new(1, -1),
                ChunkPos::new(-1, 0),
                ChunkPos::new(0, 0),
                ChunkPos::new(1, 0),
                ChunkPos::new(-1, 1),
                ChunkPos::new(0, 1),
                ChunkPos::new(1, 1),
            ]
        );
        assert_eq!(area.iter().count() as u64, area.count());
    }

    #[test]
    fn ring_split_and_alternating_keep_the_selected_set() {
        let base = make_area(ShapeKind::Circle, PatternKind::Ring, 6, 6);
        let mut expected: Vec<_> = base.iter().collect();
        expected.sort_unstable();
        for options in [
            RingOptions::new(2, true, false),
            RingOptions::new(2, false, true),
            RingOptions::new(2, true, true),
        ] {
            let area = base.with_ring_options(options);
            let mut coords: Vec<_> = area.iter().collect();
            coords.sort_unstable();
            assert_eq!(coords, expected, "{options:?}");
        }
    }

    #[test]
    fn strip_walks_columns_of_the_requested_width() {
        let area = make_area(ShapeKind::Square, PatternKind::Strip, 2, 2).with_strip_width(2);
        let coords: Vec<_> = area.iter().take(4).collect();
        assert_eq!(
            coords,
            vec![
                ChunkPos::new(-2, -2),
                ChunkPos::new(-1, -2),
                ChunkPos::new(-2, -1),
                ChunkPos::new(-1, -1),
            ]
        );
        assert_eq!(area.iter().count() as u64, area.count());
    }

    #[test]
    fn ring_width_below_one_is_clamped() {
        assert_eq!(RingOptions::new(0, false, false).width, 1);
        let area = make_area(ShapeKind::Square, PatternKind::Strip, 2, 2).with_strip_width(0);
        assert_eq!(area.strip_width(), 1);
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
