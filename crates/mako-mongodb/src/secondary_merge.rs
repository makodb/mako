//! Merge sorted scans over point prefixes. Heads retain record incarnations;
//! documents and residual filters are evaluated when a head is returned.
use crate::{
    error::Result,
    index_scan::Step,
    merge_slots::Slots,
    record_set::RecordSet,
    secondary_bounds::Plan,
    secondary_scan::Index,
    secondary_step::Scan,
    sort::Sort,
    storage::{DocumentTransaction, RecordRef},
};
use bson::FieldPath;

use std::{cmp::Ordering, ops::Range};

struct Head {
    sort: Range<usize>,
    generation: Option<[u8; 12]>,
}

struct Branch {
    scan: Scan,
    head: Option<Head>,
}

pub(crate) struct Merge {
    branches: Vec<Branch>,
    reverse: bool,
    prefix: usize,
    fields: usize,
    seen: Option<RecordSet>,
    slots: Slots,
}

impl Merge {
    pub fn plan(index: &Index, plan: &Plan, sort: &Sort) -> Option<Self> {
        let paths = index.paths.as_ref()?;
        let prefix = plan
            .components
            .iter()
            .take_while(|field| {
                !field.logical.intervals.is_empty()
                    && field
                        .logical
                        .intervals
                        .iter()
                        .all(|interval| interval.lower == interval.upper)
            })
            .count();
        if prefix == 0 || prefix == plan.components.len() {
            return None;
        }
        // The reference explosion rule rejects any multikey field in the
        // remaining index suffix, including fields after the requested sort.
        if paths[prefix..].iter().any(|path| !path.is_empty()) {
            return None;
        }
        if sort.fields.len() > plan.components.len() - prefix {
            return None;
        }
        let mut reverse = None;
        for ((path, ascending), field) in sort.fields.iter().zip(&plan.components[prefix..]) {
            if field.hashed || path.join_names(".") != field.name {
                return None;
            }
            let backwards = *ascending == field.descending;
            if reverse.is_some_and(|previous| previous != backwards) {
                return None;
            }
            reverse = Some(backwards);
        }
        let mut prefixes = vec![Vec::new()];
        for field in &plan.components[..prefix] {
            let count = prefixes.len().checked_mul(field.logical.intervals.len())?;
            if count > 200 {
                return None;
            }
            prefixes = prefixes
                .into_iter()
                .flat_map(|prefix| {
                    (0..field.logical.intervals.len()).map(move |i| {
                        let mut next = prefix.clone();
                        next.push(i);
                        next
                    })
                })
                .collect();
        }
        let variants: Vec<Vec<_>> = (0..prefix)
            .map(|field| {
                (0..plan.components[field].logical.intervals.len())
                    .map(|point| plan.point_variant(field, point))
                    .collect()
            })
            .collect();
        let mut scan_budget = 8 * 1024 * 1024;
        let reverse = reverse.unwrap_or(false);
        let branches: Vec<_> = prefixes
            .into_iter()
            .enumerate()
            .map(|(slot, points)| Branch {
                scan: Scan::new(
                    plan.point_prefix(
                        points
                            .iter()
                            .enumerate()
                            .map(|(field, point)| variants[field][*point].clone())
                            .collect(),
                        &mut scan_budget,
                    ),
                    reverse,
                    false,
                    slot,
                ),
                head: None,
            })
            .collect();
        Some(Self {
            slots: Slots::new(branches.len() * 2),
            branches,
            reverse,
            prefix,
            fields: sort.fields.len(),
            seen: paths
                .iter()
                .any(|path| !path.is_empty())
                .then(RecordSet::new),
        })
    }

    pub fn next(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        index: &Index,
    ) -> Result<Option<(Vec<u8>, RecordRef)>> {
        let records = self.branches.len();
        for (i, branch) in self.branches.iter_mut().enumerate() {
            while branch.head.is_none() && !branch.scan.exhausted() {
                let (key, record) = match branch.scan.work(tx, index, &mut self.slots)? {
                    Step::Advanced(row) => row,
                    Step::NeedTime => continue,
                    Step::Eof => break,
                };
                let accepted = if let Some(seen) = &mut self.seen {
                    seen.insert(key[key.len() - 12..].to_vec())?
                } else {
                    true
                };
                let sort_span = if accepted {
                    Some(branch.scan.plan.sort_span(&key, self.prefix, self.fields)?)
                } else {
                    None
                };
                if let Some(sort) = sort_span {
                    let (key, generation) = record.into_parts();
                    self.slots.set(records + i, key)?;
                    branch.head = Some(Head { sort, generation });
                }
            }
        }
        let mut selected: Option<usize> = None;
        for (i, branch) in self.branches.iter().enumerate() {
            let Some(head) = &branch.head else { continue };
            let replace = if let Some(previous) = selected {
                let old = self.branches[previous]
                    .head
                    .as_ref()
                    .expect("selected merge head");
                let order = self
                    .slots
                    .compare(i, head.sort.clone(), previous, old.sort.clone())?;
                order
                    == if self.reverse {
                        Ordering::Greater
                    } else {
                        Ordering::Less
                    }
            } else {
                true
            };
            if replace {
                selected = Some(i);
            }
        }
        let Some(i) = selected else { return Ok(None) };
        let head = self.branches[i].head.take().expect("selected merge head");
        let key = self.slots.get(i)?.expect("head continuation");
        let record = self.slots.take(records + i)?.expect("head record key");
        Ok(Some((key, RecordRef::from_parts(record, head.generation))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{query::Query, storage::Store, update::Update};
    use bson::{doc, Bson};

    #[test]
    fn spilled_keys_and_record_references_preserve_reopened_cursor_lifetimes() {
        for multikey in [false, true] {
            for direction in [1, -1] {
                let directory = tempfile::tempdir().unwrap();
                let store = Store::open(directory.path()).unwrap();
                let mut worker = store.attach_worker().unwrap();
                let prefix = "a\0".repeat(6000);
                let identifier = |i| format!("{}:{i:02}", "id".repeat(1200));
                for i in 0..16 {
                    let a = if multikey {
                        Bson::Array(vec![(i % 4).into(), 9.into()])
                    } else {
                        Bson::Int32(i % 4)
                    };
                    store
                        .transaction(&mut worker, |tx| {
                            tx.insert("spilled_merge", "rows",
                        &doc! {"_id":identifier(i),"a":a,"b":format!("{prefix}{i:02}"),"ordinal":i})
                        })
                        .unwrap();
                }
                let definition =
                    crate::index_spec::normalize(&doc! {"key":{"a":1,"b":1},"name":"candidate"})
                        .unwrap();
                store
                    .create_indexes(&mut worker, "spilled_merge", "rows", &[definition])
                    .unwrap();
                drop(worker);
                drop(store);
                let store = Store::open(directory.path()).unwrap();
                let mut worker = store.attach_worker().unwrap();
                let (index, mut merge) = store
                    .transaction(&mut worker, |tx| {
                        let index = tx
                            .resolve_secondary_hint(
                                "spilled_merge",
                                "rows",
                                &Bson::String("candidate".into()),
                                false,
                            )?
                            .unwrap();
                        let query = Query::parse(&doc! {"a":{"$in":[0,1,2,3]}})?;
                        let plan = Plan::new(&index, &query)?;
                        let sort = Sort::parse(&doc! {"b":direction})?.unwrap();
                        let mut merge = Merge::plan(&index, &plan, &sort).unwrap();
                        // Both the ordered keys and physical document keys exceed
                        // this cache, exercising their shared disk-backed lifetime.
                        merge.slots = Slots::with_limit(merge.branches.len() * 2, 128);
                        Ok((index, merge))
                    })
                    .unwrap();
                let first = store
                    .transaction(&mut worker, |tx| {
                        let (key, record) = merge.next(tx, &index)?.unwrap();
                        Ok(tx
                            .fetch_secondary_reference(&index, &key, &record)?
                            .unwrap()
                            .get_i32("ordinal")
                            .unwrap())
                    })
                    .unwrap();
                assert_eq!(first, if direction == 1 { 0 } else { 15 });
                let moved = if direction == 1 { 1 } else { 14 };
                store
                    .transaction(&mut worker, |tx| {
                        let update = Update::parse(
                            &Bson::Document(doc! {"$set":{"b":format!("{prefix}20")}}),
                            false,
                            &[],
                        )?;
                        tx.update_next(
                            "spilled_merge",
                            "rows",
                            None,
                            &Query::parse(&doc! {"_id":identifier(moved)})?,
                            &update,
                            false,
                        )?;
                        Ok(())
                    })
                    .unwrap();
                let mut actual = vec![first];
                loop {
                    let result = store
                        .transaction(&mut worker, |tx| {
                            let Some((key, record)) = merge.next(tx, &index)? else {
                                return Ok(None);
                            };
                            Ok(Some(tx.fetch_secondary_reference(&index, &key, &record)?))
                        })
                        .unwrap();
                    match result {
                        None => break,
                        Some(None) => (),
                        Some(Some(row)) => actual.push(row.get_i32("ordinal").unwrap()),
                    }
                }
                let mut expected: Vec<_> = (0..16).filter(|i| *i != moved).collect();
                if direction == -1 {
                    expected.reverse();
                }
                if direction == 1 && !multikey {
                    expected.push(moved);
                }
                assert_eq!(
                    actual, expected,
                    "multikey={multikey}, direction={direction}"
                );
                for slot in 0..merge.branches.len() * 2 {
                    assert_eq!(merge.slots.get(slot).unwrap(), None);
                }
            }
        }
    }
}
