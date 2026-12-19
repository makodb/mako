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
    offset: usize,
    record: RecordRef,
}

impl Intersection {
    pub fn work(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        left: &mut Scan,
        index: &Index,
        positions: &mut Slots,
    ) -> Result<Step<(Vec<u8>, RecordRef)>> {
        let side = self.pending.as_ref().map_or(0, |prev| 1 - prev.side);
        let (scan, index, slots) = if side == 0 {
            (left, index, positions)
        } else {
            (&mut self.scan, &self.right, &mut self.positions)
        };
        self.works[side] += 1;
        let (key, record) = match scan.work(tx, index, slots)? {
            Step::Advanced(entry) => entry,
            Step::NeedTime => return Ok(Step::NeedTime),
            Step::Eof => return Ok(Step::Eof),
        };
        // A clustered record address includes its order key. Comparing the
        // sequence numbers alone would lose that physical ordering.
        let offset = crate::ordered_key::component_len(&key, scan.plan.components[0].descending)?;
        if let Some(prev) = &self.pending {
            match key[offset..].cmp(&prev.key[prev.offset..]) {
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
        self.pending = Some(Pending {
            side,
            key,
            offset,
            record,
        });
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
        let mut plans = Vec::new();
        let mut assignments = Vec::new();
        for &pos in positions {
            let index = &indexes[pos];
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
            if point(left)
                && point(right)
                && left.components[0].name != right.components[0].name
                && indexes[assignments[0]].wildcard.is_none()
                && rhs.wildcard.is_none()
            {
                let both = Box::new(Intersection {
                    right: Index {
                        id: rhs.id,
                        spec: rhs.spec.clone(),
                        paths: rhs.paths.clone(),
                        wildcard: None,
                    },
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
            Self::with_output(plans, false, output, Vec::new()).with_index_positions(&assignments);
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
