//! Generate S2 index keys within the descriptor's expansion budget.
//! Charge all active cells before merging siblings. Normalizing while
//! refining frees up space too early and changes both the keys and their
//! count. It also repeatedly sorts large coverings at low index versions.
use crate::error::Result;
use s2rst::s2::{
    region_coverer::RegionCoverer, Cap, Cell, CellId, CellUnion, LevelMod, Loop, Point, Polygon,
    Rect, Region,
};
use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;

// Indexing uses overlap of cell interiors. A polygon touching a cell
// only along an edge or at a single vertex is assigned to the adjacent
// cell on the inside of the ring.
#[derive(Debug)]
pub(super) struct Area(pub Box<Polygon>);

impl Region for Area {
    fn cap_bound(&self) -> Cap {
        self.0.cap_bound()
    }

    fn rect_bound(&self) -> Rect {
        self.0.rect_bound()
    }

    fn cell_union_bound(&self) -> Vec<CellId> {
        self.0.cell_union_bound()
    }

    fn contains_point(&self, point: &Point) -> bool {
        self.0.contains_point(point)
    }

    fn contains_cell(&self, cell: &Cell) -> bool {
        if self.0.num_loops() == 1 {
            self.0.loop_at(0).contains_loop(&Loop::from_cell(cell))
        } else {
            self.0.contains_polygon(&Polygon::from_cell(cell))
        }
    }

    fn intersects_cell(&self, cell: &Cell) -> bool {
        if self.0.num_loops() == 1 {
            self.0.loop_at(0).intersects_loop(&Loop::from_cell(cell))
        } else {
            self.0.intersects_polygon(&Polygon::from_cell(cell))
        }
    }
}

struct Candidate<T> {
    cell: T,
    children: Vec<(T, bool)>,
    priority: Reverse<(u8, usize, usize)>,
}

impl<T> PartialEq for Candidate<T> {
    fn eq(&self, other: &Self) -> bool {
        self.priority == other.priority
    }
}
impl<T> Eq for Candidate<T> {}
impl<T> PartialOrd for Candidate<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl<T> Ord for Candidate<T> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.priority.cmp(&other.priority)
    }
}

pub(super) fn keys(region: &dyn Region, options: &RegionCoverer) -> Result<Vec<CellId>> {
    let initial = RegionCoverer {
        max_cells: 4,
        max_level: options.max_level,
        ..Default::default()
    }
    .fast_covering(region);
    let result = s2_cover(region, options, initial.cell_ids().iter().copied())?;
    let covering =
        CellUnion::from_cell_ids(result).denormalize(options.min_level, LevelMod::DEFAULT);
    Ok(covering.cell_ids().to_vec())
}

/// Seed a distance ring with the cells touching the nearest vertex when
/// they can enclose the full region. Larger regions can span every face.
pub(super) fn proximity(region: &dyn Region, options: &RegionCoverer) -> Result<CellUnion> {
    use s2rst::s2::{metric::MIN_WIDTH, Face, Level};
    let cap = region.cap_bound();
    let level = MIN_WIDTH
        .max_level(2. * cap.angle_radius().radians())
        .min(options.max_level);
    let initial = if level == Level::MIN {
        Face::ALL.map(CellId::from_face).to_vec()
    } else {
        CellId::from_point(&cap.center()).vertex_neighbors(level)
    };
    Ok(CellUnion::from_cell_ids(s2_cover(
        region, options, initial,
    )?))
}

fn s2_cover(
    region: &dyn Region,
    options: &RegionCoverer,
    initial: impl IntoIterator<Item = CellId>,
) -> Result<Vec<CellId>> {
    let classify = |id: CellId| {
        let cell = Cell::from_cell_id(id);
        if !region.intersects_cell(&cell) {
            return None;
        }
        let terminal = id.level() >= options.max_level
            || id.level() >= options.min_level && region.contains_cell(&cell);
        Some((id, terminal))
    };
    refine(
        initial,
        options.min_level.as_u8(),
        options.max_cells,
        |id| id.level().as_u8(),
        classify,
        |id| id.children().into_iter(),
    )
}

pub(super) fn refine<T: Copy, I: Iterator<Item = T>>(
    initial: impl IntoIterator<Item = T>,
    min: u8,
    budget: usize,
    level: impl Fn(T) -> u8,
    classify: impl Fn(T) -> Option<(T, bool)> + Copy,
    split: impl Fn(T) -> I,
) -> Result<Vec<T>> {
    let mut pending = BinaryHeap::<Candidate<T>>::new();
    let mut result = Vec::new();
    let mut cells = initial.into_iter().filter_map(classify).collect::<Vec<_>>();
    loop {
        crate::session_cache::check_interrupt()?;
        // Refinement below a user-specified minimum level can expand
        // every covered cell. Enforce the existing geographic key limit
        // during expansion, before allocating a complete level.
        super::keys::check_count(result.len() + pending.len() + cells.len())?;
        for (cell, terminal) in cells {
            if terminal {
                result.push(cell);
                continue;
            }
            let children = split(cell).filter_map(classify).collect::<Vec<_>>();
            if children.is_empty() {
                continue;
            }
            let finished = children.iter().filter(|(_, done)| *done).count();
            if finished == 4 && level(cell) >= min {
                result.push(cell);
            } else {
                // Explore coarser cells and cheaper refinements first.
                let priority = Reverse((level(cell), children.len(), finished));
                pending.push(Candidate {
                    cell,
                    children,
                    priority,
                });
            }
        }
        loop {
            let Some(candidate) = pending.pop() else {
                return Ok(result);
            };
            if level(candidate.cell) < min
                || candidate.children.len() == 1
                || result.len() + pending.len() + candidate.children.len() <= budget
            {
                cells = candidate.children;
                break;
            }
            result.push(candidate.cell);
        }
    }
}
