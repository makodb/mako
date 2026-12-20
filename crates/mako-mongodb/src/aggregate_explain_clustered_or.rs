//! Classic root disjunctions can use separate clustered scans. A bucket
//! reached by several intervals is unpacked only on its first match.
use super::*;
use crate::{clustered::scan::Range, explain::read::Delivery, record_set::RecordSet};

pub(super) struct Union {
    branches: Vec<(Query, Source)>,
}

impl Union {
    pub(super) fn plan(query: &Query) -> Result<Option<Self>> {
        let Some(queries) = query.distinct_disjuncts()? else {
            return Ok(None);
        };
        let mut branches = Vec::with_capacity(queries.len());
        for mut query in queries {
            query.normalize();
            query.order_secondary_explain_filter(Some(&["_id".into()]));
            let parsed = query.explain_ordered_filter()?;
            if !Range::from_parsed(&parsed)?.bounded() {
                // An unindexed branch requires a collection scan of the
                // complete disjunction. No separate scans are useful here.
                return Ok(None);
            }
            let source = Source::documents(&query, &parsed, false, true)?;
            branches.push((query, source));
        }
        Ok(Some(Self { branches }))
    }

    pub(super) fn visit(
        &self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        stats: &mut Stats,
        nested: bool,
        mut output: impl FnMut(Option<&mut DocumentTransaction<'_>>, Option<Value>) -> Result<bool>,
    ) -> Result<()> {
        let start = Instant::now();
        let mut seen = RecordSet::new();
        for (query, source) in &self.branches {
            let mut branch = Stats::default();
            if !stats.stopped {
                source.visit_from(
                    tx,
                    ns,
                    query,
                    &mut branch,
                    Delivery {
                        skip_keys: 0,
                        nested,
                    },
                    |storage, doc| {
                        let doc = doc.expect("clustered scan fetches each record");
                        let id = doc.get("_id").expect("clustered identifier");
                        if !seen.insert(crate::ordered_key::encode(id)?)? {
                            stats.duplicates += 1;
                            return Ok(true);
                        }
                        stats.visited += 1;
                        stats.matched += 1;
                        output(storage, Some(Value::from_document(doc)?))
                    },
                )?;
                stats.docs += branch.docs;
                stats.works += branch.works;
                stats.stopped = branch.stopped;
            } else {
                branch.stopped = true;
            }
            stats.branches.push(branch);
        }
        stats.ms = start.elapsed().as_millis() as u64;
        Ok(())
    }

    pub(super) fn render(&self, stats: Option<&Stats>) -> Document {
        let empty = Stats::default();
        let s = stats.unwrap_or(&empty);
        let mut union = stage(
            "OR",
            &Document::new(),
            stats,
            s.works,
            s.matched,
            !s.stopped,
        );
        if stats.is_some() {
            union.insert("dupsTested", number(s.matched + s.duplicates));
            union.insert("dupsDropped", number(s.duplicates));
        }
        let children = self
            .branches
            .iter()
            .enumerate()
            .map(|(i, (_, source))| source.render(s.branches.get(i)))
            .collect::<Vec<_>>();
        union.insert("inputStages", children);
        union
    }
}
