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

struct Candidate {
    cell: CellId,
    children: Vec<(CellId, bool)>,
    priority: Reverse<(u8, usize, usize)>,
}

impl PartialEq for Candidate {
    fn eq(&self, other: &Self) -> bool {
        self.priority == other.priority
    }
}
impl Eq for Candidate {}
impl PartialOrd for Candidate {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Candidate {
    fn cmp(&self, other: &Self) -> Ordering {
        self.priority.cmp(&other.priority)
    }
}

pub(super) fn keys(region: &dyn Region, options: &RegionCoverer) -> Result<Vec<CellId>> {
    let mut pending = BinaryHeap::<Candidate>::new();
    let mut result = Vec::new();
    let initial = RegionCoverer {
        max_cells: 4,
        max_level: options.max_level,
        ..Default::default()
    }
    .fast_covering(region);
    let classify = |id: CellId| {
        let cell = Cell::from_cell_id(id);
        if !region.intersects_cell(&cell) {
            return None;
        }
        let terminal = id.level() >= options.max_level
            || id.level() >= options.min_level && region.contains_cell(&cell);
        Some((id, terminal))
    };
    let mut cells = initial
        .cell_ids()
        .iter()
        .copied()
        .filter_map(classify)
        .collect::<Vec<_>>();
    loop {
        crate::session_cache::check_interrupt()?;
        for (cell, terminal) in cells {
            if terminal {
                result.push(cell);
                continue;
            }
            let children = cell
                .children()
                .into_iter()
                .filter_map(classify)
                .collect::<Vec<_>>();
            if children.is_empty() {
                continue;
            }
            let finished = children.iter().filter(|(_, done)| *done).count();
            if finished == 4 && cell.level() >= options.min_level {
                result.push(cell);
            } else {
                // Explore coarser cells and cheaper refinements first.
                let priority = Reverse((cell.level().as_u8(), children.len(), finished));
                pending.push(Candidate {
                    cell,
                    children,
                    priority,
                });
            }
        }
        loop {
            let Some(candidate) = pending.pop() else {
                let covering = CellUnion::from_cell_ids(result)
                    .denormalize(options.min_level, LevelMod::DEFAULT);
                return Ok(covering.cell_ids().to_vec());
            };
            if candidate.cell.level() < options.min_level
                || candidate.children.len() == 1
                || result.len() + pending.len() + candidate.children.len() <= options.max_cells
            {
                cells = candidate.children;
                break;
            }
            result.push(candidate.cell);
        }
    }
}
