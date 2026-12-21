//! Expand the geographic search in distance order. Use disjoint key ranges
//! for successive scans while retaining multikey deduplication across them.
use super::{Near, Units, EARTH_RADIUS};
use crate::error::Result;
use crate::geo::{index::Kind, Shape};
use crate::index_bounds::Bounds;
use crate::secondary_bounds::Plan;
use crate::secondary_scan::Index;
use crate::storage::DocumentTransaction;
use s2rst::s2::{metric::AVG_EDGE, CellId, CellUnion, Level};
use std::f64::consts::PI;

struct Layout<'a> {
    index: &'a Index,
    position: usize,
    constants: Vec<Bounds>,
    planar: Option<(Plan, crate::query::Query)>,
}

impl Layout<'_> {
    fn plan(&self, cells: Bounds) -> Result<Plan> {
        let mut fields = self.constants.clone();
        fields[self.position] = cells;
        Plan::from_logical(self.index, fields)
    }

    fn occupied(&self, tx: &mut DocumentTransaction<'_>, cells: Bounds) -> Result<bool> {
        let plan = self.plan(cells)?;
        if self.constants.iter().all(|b| b == &Bounds::all()) {
            return Ok(tx
                .first_secondary_entry(self.index, &plan.scan, None, false)?
                .is_some());
        }
        // Check every constrained column. A matching prefix alone is
        // insufficient when the geographic key comes first or last.
        let mut probe = crate::secondary_step::Scan::new(plan, false, false, 0);
        let mut slots = crate::merge_slots::Slots::new(1);
        loop {
            use crate::index_scan::Step;
            match probe.work(tx, self.index, &mut slots)? {
                Step::Advanced(_) => return Ok(true),
                Step::Eof => return Ok(false),
                Step::NeedTime => (),
            }
        }
    }
}

pub(super) struct Search<'a> {
    layout: Layout<'a>,
    near: &'a Near,
    kind: Kind,
    lower: f64,
    end: f64,
    step: f64,
    minimum: f64,
    scale: f64,
    padding: f64,
    visited: Bounds,
    cells: CellUnion,
    done: bool,
}

impl<'a> Search<'a> {
    pub fn new(
        tx: &mut DocumentTransaction<'_>,
        near: &'a Near,
        index: &'a Index,
        query: &crate::query::Query,
    ) -> Result<Self> {
        let kind = Kind::parse(&index.spec)?.expect("geographic index");
        use bson::FieldPath;
        let (path, _) = query.near().unwrap();
        let field = path.join_names(".");
        let position = index
            .spec
            .get_document("key")
            .unwrap()
            .keys()
            .position(|key| key == &field)
            .expect("indexed location");
        let (mut constants, covered, _) = query.proximity_constraints(index)?;
        let planar = if matches!(kind, Kind::Plane(_)) && !covered.match_all() {
            let plan = Plan::from_logical(index, constants.clone())?;
            constants.fill(Bounds::all());
            Some((plan, covered))
        } else {
            None
        };
        let layout = Layout {
            index,
            position,
            constants,
            planar,
        };
        // The search works in meters even when a legacy nearSphere
        // predicate requests its result in radians. Scale both endpoints
        // once, before adjusting the step for successive annuli.
        let scale = if matches!(near.units, Units::Radians(_)) {
            EARTH_RADIUS
        } else {
            1.
        };
        let cap = match (near.units, kind) {
            (Units::Meters(_) | Units::Radians(_), _) => PI * EARTH_RADIUS,
            (Units::Planar, Kind::Plane(grid)) => {
                let side = grid.max - grid.min;
                let far = |x: f64| (grid.max - x).abs().max((grid.min - x).abs());
                let radius = far(near.center.x).hypot(far(near.center.y));
                (1.5 * side).max(radius.next_up())
            }
            _ => near.max * scale,
        };
        let end = (near.max * scale).min(cap);
        let step = if near.min * scale < end {
            initial_radius(tx, near, &layout, kind, end)?
        } else {
            end
        };
        // A planar cell can contribute an entire diagonal of error.
        // Never shrink the interval below half that distance.
        let minimum = if let Kind::Plane(grid) = kind {
            let span = grid.max - grid.min;
            let side = span / 2f64.powi(grid.bits as i32);
            let half = ((side * side * 2.).sqrt() + 0.001 * span / 4294967296.) / 2.;
            if matches!(near.units, Units::Planar) {
                half
            } else {
                half * (PI * EARTH_RADIUS / 180.)
            }
        } else {
            0.
        };
        let padding = if matches!(near.units, Units::Planar) {
            (end + near.center.x.abs().max(near.center.y.abs())) * f64::EPSILON
        } else {
            0.
        };
        Ok(Self {
            layout,
            near,
            kind,
            lower: near.min * scale,
            scale,
            padding,
            end,
            step,
            minimum,
            visited: Bounds::empty(),
            cells: CellUnion::new(),
            done: near.min * scale > end,
        })
    }

    /// The 2d index packs a multivalued companion field into a
    /// single array value. For those keys recheck the document instead
    /// of rejecting an array that may contain the requested scalar.
    pub(super) fn key_may_match(&self, key: &[u8]) -> Result<bool> {
        let Some((plan, _)) = &self.layout.planar else {
            return Ok(true);
        };
        if matches!(
            plan.step_check(key, false)?,
            crate::secondary_bounds::Check::Valid
        ) {
            return Ok(true);
        }
        let mut offset = 0;
        for component in &plan.components {
            if crate::ordered_key::array_component(&key[offset..], component.descending) {
                return Ok(true);
            }
            offset += crate::ordered_key::component_len(&key[offset..], component.descending)?;
        }
        Ok(false)
    }

    pub(super) fn key_filter(&self) -> Option<&crate::query::Query> {
        self.layout.planar.as_ref().map(|(_, query)| query)
    }

    fn envelope(&mut self, lower: f64, upper: f64) -> Result<Bounds> {
        match (self.near.units, self.kind) {
            (Units::Radians(_), Kind::Plane(grid)) => {
                // A 2d index cannot wrap. Expand the Cartesian scan at the
                // latitude with the smallest longitudinal scale.
                let radius = upper.to_degrees();
                let latitude = self.near.center.y;
                let north = (latitude + radius).clamp(-89., 89.).to_radians().cos();
                let south = (latitude - radius).clamp(-89., 89.).to_radians().cos();
                // Longitude convergence widens both edges of the search.
                let expansion = radius / north.min(south);
                grid.ring(
                    self.near.center,
                    (lower.to_degrees() - expansion).max(0.),
                    radius + expansion,
                )
            }
            (Units::Planar, Kind::Plane(grid)) => grid.ring(self.near.center, lower, upper),
            (Units::Radians(p), Kind::Sphere(sphere)) => Shape::Cap(
                p,
                (upper * (1.0 + 1e-15)).min(PI),
            )
            .spherical_bounds(lower, sphere, Some(&mut self.cells)),
            (Units::Meters(p), Kind::Sphere(sphere)) => Shape::Cap(
                p,
                ((upper * (1.0 + 1e-15)) / EARTH_RADIUS).min(PI),
            )
            .spherical_bounds(lower / EARTH_RADIUS, sphere, Some(&mut self.cells)),
            _ => self.near.bounds(self.kind),
        }
    }

    pub(super) fn interval(&self, previous: Option<f64>, buffered: u64) -> super::scan::Interval {
        super::scan::Interval {
            lower: previous.unwrap_or_else(|| (self.near.min * self.scale - self.padding).max(0.)),
            upper: if self.done {
                self.end + self.padding
            } else {
                self.lower
            },
            inclusive: self.done,
            buffered,
            returned: 0,
        }
    }

    pub fn adjust(&mut self, rows: usize) {
        match rows {
            0..300 => self.step *= 2.,
            601.. => self.step /= 2.,
            _ => (),
        }
    }

    pub fn next(&mut self) -> Result<Option<(Plan, f64, f64)>> {
        if self.done {
            return Ok(None);
        }
        crate::session_cache::check_interrupt()?;
        let lower = self.lower;
        self.step = self.step.max(self.minimum);
        let upper = (lower + self.step).max(lower.next_up()).min(self.end);
        self.done = upper >= self.end;
        self.lower = upper;
        let (lower, upper) = (lower / self.scale, upper / self.scale);
        let bounds = self.envelope(lower, upper)?;
        let new = bounds.intersect(&self.visited.complement());
        self.visited = std::mem::replace(&mut self.visited, Bounds::empty()).union(bounds);
        Ok(Some((self.layout.plan(new)?, lower, upper)))
    }
}

// Probe successively coarser neighborhoods around the query point.
// One index entry suffices at each level. There is no need to fetch
// documents, count matches, or include the probes in the result scans.
fn initial_radius(
    tx: &mut DocumentTransaction<'_>,
    near: &Near,
    layout: &Layout<'_>,
    kind: Kind,
    end: f64,
) -> Result<f64> {
    let mut occupied = |cells| -> Result<bool> {
        crate::session_cache::check_interrupt()?;
        layout.occupied(tx, cells)
    };
    match (near.units, kind) {
        (Units::Meters(p) | Units::Radians(p), Kind::Sphere(sphere)) => {
            let center = CellId::from_point(&p);
            for level in (1..=23).rev() {
                let level = Level::new(level);
                let step = 3. * (AVG_EDGE.value(level) * EARTH_RADIUS);
                if step >= end {
                    break;
                }
                let mut ranges = Vec::new();
                for id in center.vertex_neighbors(level) {
                    ranges.push(crate::geo::bounds::cell_range(id, sphere.version)?);
                }
                if occupied(Bounds::union_all(ranges))? {
                    return Ok(step);
                }
            }
        }
        (Units::Planar | Units::Radians(_), Kind::Plane(grid)) => {
            let spherical = matches!(near.units, Units::Radians(_));
            let maximum = if spherical {
                end.min(PI * EARTH_RADIUS / 1000.)
            } else {
                end
            };
            for level in (1..grid.bits).rev() {
                let width = (grid.max - grid.min) / 2f64.powi(level as i32);
                let step = if spherical {
                    (3. * width).to_radians() * EARTH_RADIUS
                } else {
                    3. * width
                };
                if step >= maximum {
                    break;
                }
                if step > 0. && occupied(grid.neighbors(near.center, level)?)? {
                    return Ok(step);
                }
            }
            return Ok(maximum);
        }
        _ => {}
    }
    Ok(end)
}
