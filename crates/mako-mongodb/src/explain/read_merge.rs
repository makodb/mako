//! Native grouping can consume a merge of secondary scans. Build one
//! logical IXSCAN per equality prefix and collect actual branch counters.
use super::*;
use crate::{secondary_merge::Merge, sort::Sort};

pub(super) struct MergeSource {
    order: Sort,
    shape: Document,
}

impl Source {
    pub(crate) fn merge_order(&mut self, query: &Query, sort: &Sort) -> Result<bool> {
        let Path::Index(index) = &mut self.path else {
            return Ok(false);
        };
        let Some((key, plan)) = &index.secondary else {
            return Ok(false);
        };
        if index.count || key.dedup() {
            return Ok(false);
        }
        let Some(merge) = Merge::plan(key, plan, sort) else {
            return Ok(false);
        };
        let mut inputs = Vec::new();
        for (scan, _) in merge.branches() {
            let bounds = query.explain_secondary_bounds(&scan.plan, merge.reverse())?;
            let mut fields = index_fields(&key.spec, Some(key), false, bounds)?;
            if merge.reverse() {
                fields.insert("direction", "backward");
            }
            inputs.push(index_stage(&fields, false, None, None));
        }
        index.merge = Some(Box::new(MergeSource {
            order: sort.clone(),
            shape: doc! {"stage":"SORT_MERGE","sortPattern":merge.sort_pattern().clone(),"inputStages":inputs},
        }));
        Ok(true)
    }

    pub(crate) fn sort_from_keys(&self, sort: &Sort) -> bool {
        let Path::Index(index) = &self.path else {
            return false;
        };
        let Some((key, plan)) = &index.secondary else {
            return false;
        };
        !key.dedup()
            && self.filter.is_empty()
            && crate::collation::matches_index(&key.spec)
            && sort.fields.iter().all(|(path, _)| {
                plan.components
                    .iter()
                    .any(|c| !c.hashed && c.name == path.join_names("."))
            })
    }
}

impl MergeSource {
    pub(super) fn render(&self, filter: Option<&Document>) -> Document {
        if let Some(filter) = filter {
            let mut fetch = doc! {"stage":"FETCH"};
            if !filter.is_empty() {
                fetch.insert("filter", filter);
            }
            fetch.insert("inputStage", self.shape.clone());
            fetch
        } else {
            self.shape.clone()
        }
    }

    pub(super) fn run(
        &self,
        tx: &mut DocumentTransaction<'_>,
        indexed: &Indexed,
        stats: &mut Stats,
        skip: u64,
        mut output: impl FnMut(
            &mut DocumentTransaction<'_>,
            &mut Stats,
            Option<Document>,
        ) -> Result<bool>,
    ) -> Result<()> {
        let (key, plan) = indexed.secondary.as_ref().unwrap();
        let mut merge = Merge::plan(key, plan, &self.order).expect("validated merge");
        while let Some((bytes, record)) = merge.next(tx, key)? {
            stats.visited += 1;
            if stats.visited <= skip {
                continue;
            }
            let row = if indexed.fetch || indexed.materialize_key {
                let Some(row) = tx.fetch_secondary_reference(key, &bytes, &record)? else {
                    continue;
                };
                Some(row)
            } else {
                None
            };
            if !output(tx, stats, row)? {
                break;
            }
        }
        for (scan, _) in merge.branches() {
            let keys = scan.stats.keys as u64;
            let seeks = scan.stats.seeks as u64;
            stats.keys += keys;
            stats.seeks += seeks;
            stats.branches.push(Stats {
                keys,
                seeks,
                visited: keys,
                stopped: !scan.exhausted(),
                ..Stats::default()
            });
        }
        Ok(())
    }
}
