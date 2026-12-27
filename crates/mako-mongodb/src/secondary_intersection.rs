//! Two equality scans are both ordered by record address. Keep the
//! furthest address reached, advancing the other stream one key per work
//! cycle. Only the common records have to be fetched and rechecked.
use super::*;
use crate::storage::RecordRef;
use std::cmp::Ordering;

pub(super) struct Intersection {
    pub right: Index,
    pub scan: Scan,
    positions: Slots,
    pending: Option<Pending>,
    pub failed: [u64; 2],
    pub works: [u64; 2],
}

struct Pending {
    side: usize,
    key: Vec<u8>,
    record: RecordRef,
}

impl Intersection {
    pub fn work(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        left: &mut Scan,
        index: &Index,
        positions: &mut Slots,
        primary: Option<&mut Identifier>,
    ) -> Result<Step<(Vec<u8>, RecordRef)>> {
        let side = self.pending.as_ref().map_or(0, |prev| 1 - prev.side);
        self.works[side] += 1;
        let step = if side == 0 {
            if let Some(id) = primary {
                id.scan.work(tx, &id.database, &id.collection, false)?
            } else {
                left.work(tx, index, positions)?
            }
        } else {
            self.scan.work(tx, &self.right, &mut self.positions)?
        };
        let (key, record) = match step {
            Step::Advanced(entry) => entry,
            Step::NeedTime => return Ok(Step::NeedTime),
            Step::Eof => return Ok(Step::Eof),
        };
        // A clustered record address includes its order key. Comparing the
        // sequence numbers alone would lose that physical ordering.
        if let Some(prev) = &self.pending {
            match record.address().cmp(prev.record.address()) {
                Ordering::Less => return Ok(Step::NeedTime),
                Ordering::Equal => {
                    let prev = self.pending.take().unwrap();
                    let common = if side == 0 {
                        (key, record)
                    } else {
                        (prev.key, prev.record)
                    };
                    return Ok(Step::Advanced(common));
                }
                Ordering::Greater => self.failed[prev.side] += 1,
            }
        }
        self.pending = Some(Pending { side, key, record });
        Ok(Step::NeedTime)
    }
}

impl Executor {
    pub(crate) fn read_choices(
        query: &Query,
        indexes: &[Index],
        positions: &[usize],
        output: Output,
    ) -> Result<Self> {
        Self::read_choices_with_limits(query, indexes, positions, output, Vec::new(), true)
    }

    pub(crate) fn read_choices_with_limits(
        query: &Query,
        indexes: &[Index],
        positions: &[usize],
        output: Output,
        cardinality: Vec<Cardinality>,
        allow_intersection: bool,
    ) -> Result<Self> {
        let mut plans = Vec::new();
        let mut assignments = Vec::new();
        for &pos in positions {
            let index = &indexes[pos];
            if index.identifier() {
                let bounds = query.identifier_bounds()?.expect("bounded primary trial");
                plans.push((
                    Plan::from_logical(index, vec![bounds])?,
                    0,
                    false,
                    query.clone(),
                ));
                assignments.push(pos);
                continue;
            }
            let mut filter = query.clone();
            filter.prepare_secondary_expression_constants(index)?;
            for (plan, prefix, filter) in filter.secondary_fetch_plans(index)? {
                plans.push((plan, prefix, false, filter));
                assignments.push(pos);
            }
        }

        // Intersect two separate, ordinary, single-field point scans.
        // Other families can require a sort, a hash table or a union.
        let intersection = if let [(left, ..), (right, ..)] = plans.as_slice() {
            let point = |plan: &Plan| matches!(plan.components.as_slice(), [c] if !c.hashed && c.logical.is_point());
            let rhs = &indexes[assignments[1]];
            if allow_intersection
                && point(left)
                && point(right)
                && left.components[0].name != right.components[0].name
                && indexes[assignments[0]].wildcard.is_none()
                && !rhs.identifier()
                && rhs.wildcard.is_none()
            {
                let both = Box::new(Intersection {
                    right: rhs.clone(),
                    scan: Scan::new(right.clone(), false, rhs.dedup(), 0),
                    positions: Slots::new(1),
                    pending: None,
                    failed: [0, 0],
                    works: [0, 0],
                });
                plans.push((left.clone(), 0, false, query.clone()));
                assignments.push(assignments[0]);
                Some(both)
            } else {
                None
            }
        } else {
            None
        };
        let mut exec =
            Self::with_output(plans, false, output, cardinality).with_index_positions(&assignments);
        for candidate in &mut exec.candidates {
            candidate
                .scan
                .set_dedup_before_start(indexes[candidate.index_position].dedup());
        }
        if let Some(both) = intersection {
            exec.candidates.last_mut().unwrap().intersection = Some(both);
        }
        Ok(exec)
    }

    /// A merge intersection is ordered by record address, so it cannot
    /// supply a requested field order even when either input could do so.
    pub(crate) fn order_choices(
        &mut self,
        indexes: &[Index],
        sort: &crate::sort::Sort,
        allow_disk: bool,
    ) -> Result<()> {
        for (slot, candidate) in self.candidates.iter_mut().enumerate() {
            let index = &indexes[candidate.index_position];
            let order = if candidate.intersection.is_some() {
                None
            } else {
                crate::secondary_scan::index_order(index, sort, &candidate.scan.plan)?
            };
            match order {
                None => {
                    candidate.sort = Some(crate::secondary_sort_trial::Blocking::new(
                        sort.clone(),
                        allow_disk,
                    ))
                }
                Some(true) => {
                    candidate.scan =
                        Scan::new(candidate.scan.plan.clone(), true, index.dedup(), slot)
                }
                Some(false) => (),
            }
        }
        Ok(())
    }

    pub(crate) fn register_access(
        &self,
        tx: &DocumentTransaction<'_>,
        database: &str,
        indexes: &[Index],
    ) {
        tx.index_access(database, self.selected_index(indexes).id);
        if let Some(other) = &self.candidates[0].intersection {
            tx.index_access(database, other.right.id);
        }
    }
}
