//! Merge identifier index branches without fetching their documents ahead of
//! the chosen row. Each branch retains its own continuation and record head.
use crate::{
    error::Result,
    index_bounds::Bounds,
    storage::{DocumentTransaction, RecordRef},
};
use bson::Document;
use std::collections::HashSet;

struct Branch {
    bounds: Bounds,
    after: Option<Vec<u8>>,
    head: Option<(Vec<u8>, RecordRef)>,
    exhausted: bool,
}

pub(crate) struct Merge {
    branches: Vec<Branch>,
    reverse: bool,
    buffered: HashSet<RecordRef>,
}

impl Merge {
    pub fn new(branches: Vec<Bounds>, reverse: bool) -> Self {
        Self {
            branches: branches
                .into_iter()
                .map(|bounds| Branch {
                    bounds,
                    after: None,
                    head: None,
                    exhausted: false,
                })
                .collect(),
            reverse,
            buffered: HashSet::new(),
        }
    }

    pub fn next(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<Option<(Vec<u8>, Document)>> {
        loop {
            for branch in &mut self.branches {
                while branch.head.is_none() && !branch.exhausted {
                    branch.head = tx.first_identifier_reference(
                        database,
                        collection,
                        &branch.bounds,
                        branch.after.as_deref(),
                        self.reverse,
                    )?;
                    if let Some((key, record)) = &branch.head {
                        branch.after = Some(key.clone());
                        // Deduplicate before buffering. Advancing this branch
                        // now also determines which later inserts it can see.
                        if !self.buffered.insert(record.clone()) {
                            branch.head = None;
                        }
                    } else {
                        branch.exhausted = true;
                    }
                }
            }
            let next = self
                .branches
                .iter()
                .enumerate()
                .filter_map(|(i, branch)| branch.head.as_ref().map(|(key, _)| (i, key)))
                .min_by(|a, b| {
                    if self.reverse {
                        b.1.cmp(a.1)
                    } else {
                        a.1.cmp(b.1)
                    }
                })
                .map(|(i, _)| i);
            let Some(index) = next else {
                return Ok(None);
            };
            let (key, record) = self.branches[index]
                .head
                .take()
                .expect("selected branch head");
            self.buffered.remove(&record);
            let Some(document) = tx.fetch_reference(&record)? else {
                continue;
            };
            // Every branch has passed this immutable, unique identifier key.
            // Only buffered references can recur in another branch, so the
            // deduplication set stays bounded by the number of branches.
            return Ok(Some((key, document)));
        }
    }
}
