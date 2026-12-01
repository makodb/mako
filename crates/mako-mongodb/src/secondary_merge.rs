//! Merge sorted scans over point prefixes. Heads retain record incarnations;
//! documents and residual filters are evaluated when a head is returned.
use crate::{
    error::Result,
    record_set::RecordSet,
    secondary_bounds::Plan,
    secondary_scan::Index,
    sort::Sort,
    storage::{DocumentTransaction, RecordRef},
};

use std::{ops::Range, sync::Arc};

struct Head {
    sort: Range<usize>,
    record: RecordRef,
}

struct Branch {
    plan: Plan,
    after: Option<Arc<[u8]>>,
    head: Option<Head>,
    eof: bool,
}

pub(crate) struct Merge {
    branches: Vec<Branch>,
    reverse: bool,
    prefix: usize,
    fields: usize,
    seen: Option<RecordSet>,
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
            if path.join(".") != field.name {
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
        let branches = prefixes
            .into_iter()
            .map(|points| Branch {
                plan: plan.point_prefix(
                    points
                        .iter()
                        .enumerate()
                        .map(|(field, point)| variants[field][*point].clone())
                        .collect(),
                    &mut scan_budget,
                ),
                after: None,
                head: None,
                eof: false,
            })
            .collect();
        Some(Self {
            branches,
            reverse: reverse.unwrap_or(false),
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
    ) -> Result<Option<(Arc<[u8]>, RecordRef)>> {
        for branch in &mut self.branches {
            while branch.head.is_none() && !branch.eof {
                let Some((key, record)) = tx.first_secondary_reference(
                    index,
                    &branch.plan,
                    branch.after.as_deref(),
                    self.reverse,
                )?
                else {
                    branch.eof = true;
                    break;
                };
                let accepted = if let Some(seen) = &mut self.seen {
                    seen.insert(key[key.len() - 12..].to_vec())?
                } else {
                    true
                };
                let sort_span = if accepted {
                    Some(branch.plan.sort_span(&key, self.prefix, self.fields)?)
                } else {
                    None
                };
                branch.after = Some(key.into());
                if let Some(sort) = sort_span {
                    branch.head = Some(Head { sort, record });
                }
            }
        }
        let selected = self
            .branches
            .iter()
            .enumerate()
            .filter_map(|(i, branch)| {
                branch.head.as_ref().map(|head| {
                    (
                        i,
                        &branch.after.as_ref().expect("head continuation")[head.sort.clone()],
                    )
                })
            })
            .min_by(|a, b| {
                if self.reverse {
                    b.1.cmp(a.1)
                } else {
                    a.1.cmp(b.1)
                }
            })
            .map(|(i, _)| i);
        Ok(selected.map(|i| {
            let head = self.branches[i].head.take().expect("selected merge head");
            (
                self.branches[i]
                    .after
                    .as_ref()
                    .expect("head continuation")
                    .clone(),
                head.record,
            )
        }))
    }
}
