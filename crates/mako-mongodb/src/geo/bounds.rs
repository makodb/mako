//! Geographic ranges are candidate filters. FETCH always rechecks the
//! original geometry because a cell can intersect only part of a region.
use super::index::Kind;
use super::{Pair, Part, Predicate, Shape};
use crate::error::Result;
use crate::index_bounds::{Bounds, Endpoint};
use bson::Bson;
use s2rst::{
    s1::Angle,
    s2::{region_coverer::RegionCoverer, Cap, Cell, CellId, CellUnion, Level, Region},
};
use std::collections::BTreeSet;

impl Predicate {
    pub(crate) fn supports(&self, direction: &Bson) -> bool {
        match direction.as_str() {
            Some("2d") => !matches!(self.shape, Shape::Geometry(_)),
            Some("2dsphere") => matches!(self.shape, Shape::Geometry(_) | Shape::Cap(..)),
            _ => false,
        }
    }

    pub(crate) fn bounds(&self, kind: Kind) -> Result<Bounds> {
        self.shape.bounds(kind)
    }
}

impl Shape {
    pub(super) fn bounds(&self, kind: Kind) -> Result<Bounds> {
        match kind {
            Kind::Plane(grid) => {
                let (lo, hi) = match self {
                    Shape::Box(a, b) => (
                        Pair {
                            x: a.x.min(b.x),
                            y: a.y.min(b.y),
                        },
                        Pair {
                            x: a.x.max(b.x),
                            y: a.y.max(b.y),
                        },
                    ),
                    Shape::Circle(p, r) => (
                        Pair {
                            x: p.x - r,
                            y: p.y - r,
                        },
                        Pair {
                            x: p.x + r,
                            y: p.y + r,
                        },
                    ),
                    Shape::Polygon(points) => {
                        let mut lo = points[0];
                        let mut hi = points[0];
                        for point in points {
                            lo.x = lo.x.min(point.x);
                            lo.y = lo.y.min(point.y);
                            hi.x = hi.x.max(point.x);
                            hi.y = hi.y.max(point.y);
                        }
                        (lo, hi)
                    }
                    Shape::Cap(point, radius) => {
                        // The planar index orders the longitude endpoints of
                        // the spherical rectangle, including inverted spans.
                        let rect = Cap::from_center_angle(*point, Angle::from_radians(*radius))
                            .rect_bound();
                        let (a, b) = (rect.lo(), rect.hi());
                        let (x, y) = (a.lng.degrees(), b.lng.degrees());
                        (
                            Pair {
                                x: x.min(y),
                                y: a.lat.degrees(),
                            },
                            Pair {
                                x: x.max(y),
                                y: b.lat.degrees(),
                            },
                        )
                    }
                    _ => return Ok(Bounds::all()),
                };
                grid.bounds(lo, hi)
            }
            Kind::Sphere(3) => self.spherical_bounds(0., None),
            Kind::Sphere(_) => Ok(Bounds::all()),
        }
    }

    pub(super) fn spherical_bounds(
        &self,
        inner: f64,
        mut visited: Option<&mut CellUnion>,
    ) -> Result<Bounds> {
        let coverer = RegionCoverer {
            max_level: Level::new(23),
            max_cells: 20,
            ..Default::default()
        };
        let mut cells = BTreeSet::new();
        let mut cover = |cells: &mut BTreeSet<CellId>, region: &dyn Region| {
            let covering = coverer.covering(region);
            if let Some(previous) = visited.as_deref_mut() {
                // Subtracting earlier rings can split a coarse cell. Only scan
                // children intersecting this ring, leaving the rest for later.
                let new = CellUnion::from_cell_ids(
                    covering
                        .difference(previous)
                        .cell_ids()
                        .iter()
                        .copied()
                        .filter(|id| region.intersects_cell(&Cell::from(*id)))
                        .collect(),
                );
                *previous = previous.union(&new);
                cells.extend(new.cell_ids().iter().copied());
            } else {
                cells.extend(covering.cell_ids().iter().copied());
            }
        };
        match self {
            Shape::Cap(point, radius) if inner > 0. => {
                use s2rst::s2::region_intersection::RegionIntersection;
                let outer = Cap::from_center_angle(*point, Angle::from_radians(*radius));
                let hole = Cap::from_center_angle(*point, Angle::from_radians(inner));
                let ring = RegionIntersection::from_regions(vec![
                    Box::new(outer),
                    Box::new(hole.complement()),
                ]);
                cover(&mut cells, &ring);
            }
            Shape::Cap(point, radius) => cover(
                &mut cells,
                &Cap::from_center_angle(*point, Angle::from_radians(*radius)),
            ),
            Shape::Geometry(parts) => {
                for part in parts {
                    crate::session_cache::check_interrupt()?;
                    match part {
                        Part::Point(p) => cover(&mut cells, &s2rst::s2::Cell::from_point(*p)),
                        Part::Line(l) => cover(&mut cells, l),
                        Part::Area { polygon, .. } => cover(&mut cells, polygon.as_ref()),
                    }
                    if cells.len() > 512 {
                        return Ok(Bounds::all());
                    }
                }
            }
            _ => return Ok(Bounds::all()),
        }
        let mut ranges = Vec::new();
        // A stored curve or area may use a coarser covering than the query.
        // Include each ancestor as well as all descendant keys in the cell.
        let key = |c: CellId| Bson::Int64(c.id() as i64);
        let mut parents = BTreeSet::new();
        for mut cell in cells {
            ranges.push(interval(key(cell.range_min()), key(cell.range_max()))?);
            while cell.level().as_u8() > 2 {
                cell = cell.parent();
                if !parents.insert(cell) {
                    break;
                }
            }
        }
        for cell in parents {
            ranges.push(Bounds::point(crate::ordered_key::encode(&key(cell))?));
        }
        Ok(Bounds::union_all(ranges))
    }
}

fn interval(a: Bson, b: Bson) -> Result<Bounds> {
    Ok(Bounds::range(
        Endpoint::new(crate::ordered_key::encode(&a)?, true),
        Endpoint::new(crate::ordered_key::encode(&b)?, true),
    ))
}

// The 2d planner subdivides its square until it has 16 ranges. Refine a
// cell even at the limit if only one of its children intersects the region.
#[derive(Clone, Copy)]
struct Tile {
    lo: Pair,
    hi: Pair,
    prefix: u64,
    level: u32,
}

impl Tile {
    fn overlaps(self, lo: Pair, hi: Pair) -> bool {
        self.lo.x <= hi.x && self.hi.x >= lo.x && self.lo.y <= hi.y && self.hi.y >= lo.y
    }

    fn children(self, overlaps: &impl Fn(Self) -> bool) -> Vec<Self> {
        let x = self.lo.x.midpoint(self.hi.x);
        let y = self.lo.y.midpoint(self.hi.y);
        (0..4u64)
            .filter_map(|quadrant| {
                let right = quadrant & 2 != 0;
                let upper = quadrant & 1 != 0;
                let level = self.level + 1;
                let child = Self {
                    lo: Pair {
                        x: if right { x } else { self.lo.x },
                        y: if upper { y } else { self.lo.y },
                    },
                    hi: Pair {
                        x: if right { self.hi.x } else { x },
                        y: if upper { self.hi.y } else { y },
                    },
                    prefix: self.prefix | quadrant << (64 - 2 * level),
                    level,
                };
                overlaps(child).then_some(child)
            })
            .collect()
    }
}

impl super::index::Grid {
    fn bounds(self, lo: Pair, hi: Pair) -> Result<Bounds> {
        self.cover(
            |cell| cell.overlaps(lo, hi),
            |cell| cell.lo.in_box(lo, hi) && cell.hi.in_box(lo, hi),
        )
    }

    pub(super) fn ring(self, point: Pair, inner: f64, outer: f64) -> Result<Bounds> {
        let distances = |cell: Tile| {
            let min_x = point.x.clamp(cell.lo.x, cell.hi.x);
            let min_y = point.y.clamp(cell.lo.y, cell.hi.y);
            let dx = (point.x - cell.lo.x).abs().max((point.x - cell.hi.x).abs());
            let dy = (point.y - cell.lo.y).abs().max((point.y - cell.hi.y).abs());
            ((point.x - min_x).hypot(point.y - min_y), dx.hypot(dy))
        };
        self.cover(
            |cell| {
                let (near, far) = distances(cell);
                near <= outer.next_up() && far >= inner.next_down()
            },
            |cell| {
                let (near, far) = distances(cell);
                near >= inner && far <= outer
            },
        )
    }

    fn cover(
        self,
        overlaps: impl Fn(Tile) -> bool,
        contains: impl Fn(Tile) -> bool,
    ) -> Result<Bounds> {
        const BUDGET: usize = 16;
        let root = Tile {
            lo: Pair {
                x: self.min,
                y: self.min,
            },
            hi: Pair {
                x: self.max,
                y: self.max,
            },
            prefix: 0,
            level: 0,
        };
        if !overlaps(root) {
            return Ok(Bounds::empty());
        }
        let mut pending = std::collections::VecDeque::from([root]);
        let mut final_cells = Vec::new();
        while let Some(cell) = pending.pop_front() {
            if cell.level < self.bits && !contains(cell) {
                let children = cell.children(&overlaps);
                if pending.len() + final_cells.len() + children.len() <= BUDGET {
                    pending.extend(children);
                    continue;
                }
            }
            final_cells.push(cell);
        }
        let mut result = Bounds::empty();
        for cell in final_cells {
            let mask = u64::MAX.checked_shr(cell.level * 2).unwrap_or(0);
            result = result.union(interval(
                Self::key_bytes(cell.prefix),
                Self::key_bytes(cell.prefix | mask),
            )?);
        }
        Ok(result)
    }
}
