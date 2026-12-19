//! Expand the geographic search in distance order. Use disjoint key ranges
//! for successive scans while retaining multikey deduplication across them.
use super::{Near, Units, EARTH_RADIUS};
use crate::error::Result;
use crate::geo::{index::Kind, Shape};
use crate::index_bounds::Bounds;
use crate::secondary_bounds::Plan;
use crate::secondary_scan::Index;
use s2rst::s2::{metric::AVG_EDGE, CellUnion, Level};
use std::f64::consts::PI;

pub(super) struct Search<'a> {
    index: &'a Index,
    near: &'a Near,
    kind: Kind,
    lower: f64,
    end: f64,
    step: f64,
    visited: Bounds,
    cells: CellUnion,
    done: bool,
}

impl<'a> Search<'a> {
    pub fn new(near: &'a Near, index: &'a Index) -> Result<Self> {
        let kind = Kind::parse(&index.spec)?.expect("geographic index");
        // Spherical searches cover small neighborhoods at level 23. With
        // legacy 2d keys limit the initial spherical step to 0.18 degrees.
        let base = 3. * AVG_EDGE.value(Level::new(23));
        let (end, step) = match (near.units, kind) {
            (Units::Meters(_), Kind::Sphere(3)) => (PI * EARTH_RADIUS, base * EARTH_RADIUS),
            (Units::Radians(_), Kind::Sphere(3)) => (PI, base),
            (Units::Radians(_), Kind::Plane(_)) => (PI, PI / 1000.),
            (Units::Planar, Kind::Plane(grid)) => {
                let side = grid.max - grid.min;
                let far = |x: f64| (grid.max - x).abs().max((grid.min - x).abs());
                let radius = far(near.center.x).hypot(far(near.center.y));
                let step = 6. * side / f64::from(2).powi(grid.bits as i32);
                (
                    radius.next_up(),
                    if step > 0. { step } else { f64::INFINITY },
                )
            }
            _ => (near.max, f64::INFINITY),
        };
        let end = near.max.min(end);
        Ok(Self {
            index,
            near,
            kind,
            lower: near.min,
            end,
            step,
            visited: Bounds::empty(),
            cells: CellUnion::new(),
            done: near.min > end,
        })
    }

    fn envelope(&mut self, lower: f64, upper: f64) -> Result<Bounds> {
        let shape = match (self.near.units, self.kind) {
            (Units::Radians(_), Kind::Plane(_)) => {
                // A 2d index cannot wrap. Expand the Cartesian scan at the
                // latitude with the smallest longitudinal scale.
                let radius = upper.to_degrees();
                let latitude = self.near.center.y;
                let north = (latitude + radius).min(89.).to_radians().cos();
                let south = (latitude - radius).max(-89.).to_radians().cos();
                Shape::Circle(self.near.center, radius / north.min(south))
            }
            (Units::Planar, Kind::Plane(grid)) => return grid.ring(self.near.center, lower, upper),
            (Units::Radians(p), Kind::Sphere(3)) => {
                return Shape::Cap(p, upper).spherical_bounds(lower, Some(&mut self.cells))
            }
            (Units::Meters(p), Kind::Sphere(3)) => {
                return Shape::Cap(p, upper / EARTH_RADIUS)
                    .spherical_bounds(lower / EARTH_RADIUS, Some(&mut self.cells))
            }
            _ => return self.near.bounds(self.kind),
        };
        shape.bounds(self.kind)
    }

    pub fn next(&mut self) -> Result<Option<(Plan, f64, f64)>> {
        while !self.done {
            crate::session_cache::check_interrupt()?;
            let lower = self.lower;
            let upper = (lower + self.step).min(self.end);
            self.done = upper >= self.end;
            self.lower = upper;
            self.step *= 2.;
            let bounds = self.envelope(lower, upper)?;
            let new = bounds.intersect(&self.visited.complement());
            self.visited = std::mem::replace(&mut self.visited, Bounds::empty()).union(bounds);
            if new.intervals.is_empty() {
                continue;
            }
            let keys = self.index.spec.get_document("key").unwrap();
            let mut fields = vec![Bounds::all(); keys.len()];
            fields[0] = new;
            return Ok(Some((
                Plan::from_logical(self.index, fields)?,
                lower,
                upper,
            )));
        }
        Ok(None)
    }
}
