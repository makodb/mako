//! Collectionless sources share pipeline transforms, spill state and batching.
//! The producer is called only when execution actually needs another row.
use super::*;

impl Pipeline {
    pub fn page_external(
        &mut self,
        limit: usize,
        next: impl FnMut() -> Result<Option<Document>>,
    ) -> Result<(Vec<Document>, bool)> {
        self.page_external_with_storage(limit, next, None)
    }

    pub(super) fn page_external_with_storage(
        &mut self,
        limit: usize,
        mut next: impl FnMut() -> Result<Option<Document>>,
        mut storage: Option<(&mut DocumentTransaction<'_>, &str)>,
    ) -> Result<(Vec<Document>, bool)> {
        let first = std::mem::replace(&mut self.first, false);
        if first {
            for stage in &self.stages {
                if let Stage::Group(group) = stage {
                    group.validate_open()?;
                }
            }
        }
        if limit == 0 {
            return Ok((Vec::new(), !self.done));
        }
        let mut batch = Batch {
            rows: Vec::new(),
            budget: crate::cursor_batch::Budget::aggregate(first),
            limit,
        };
        if let Some(value) = self.pending.take() {
            self.emit(value, &mut batch)?;
        }
        if batch.full() {
            return Ok(self.full_batch(batch, first));
        }
        while !self.source_done {
            crate::session_cache::check_interrupt()?;
            let (start, value) = match self.next_expansion()? {
                Some(expansion) => expansion,
                None => match next()? {
                    Some(document) => (0, Value::from_document(document)?),
                    None => {
                        self.close_source(0);
                        break;
                    }
                },
            };
            if let Some(value) = self.apply_with_storage(
                value,
                start,
                storage.as_mut().map(|(tx, db)| (&mut **tx, *db)),
            )? {
                self.emit(value, &mut batch)?;
            }
            if batch.full() || self.pending.is_some() {
                return Ok(self.full_batch(batch, first));
            }
        }
        self.finish_batch(batch, first, storage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::doc;
    use std::collections::VecDeque;

    #[test]
    fn external_source_defers_reads_and_retains_expansion_between_batches() {
        let mut pipeline = Pipeline::parse_external(
            &[
                doc! {"$match":{"keep":true}}.into(),
                doc! {"$unwind":"$values"}.into(),
                doc! {"$project":{"_id":0,"value":"$values"}}.into(),
                doc! {"$limit":3}.into(),
            ],
            &Context::default(),
            true,
        )
        .unwrap();
        assert_eq!(
            pipeline
                .page_external(0, || panic!("deferred source was read"))
                .unwrap(),
            (vec![], true)
        );
        let mut source = VecDeque::from([
            doc! {"keep":false,"values":[0]},
            doc! {"keep":true,"values":[1,2]},
            doc! {"keep":true,"values":[3,4]},
            doc! {"keep":true,"values":[5]},
        ]);
        let mut result = Vec::new();
        loop {
            let (batch, more) = pipeline
                .page_external(1, || Ok(source.pop_front()))
                .unwrap();
            result.extend(batch);
            if !more {
                break;
            }
        }
        assert_eq!(
            result,
            vec![doc! {"value":1}, doc! {"value":2}, doc! {"value":3}]
        );
        assert_eq!(source.len(), 1, "limit consumed an unnecessary source row");
    }

    #[test]
    fn external_sources_keep_sort_group_and_count_in_the_pipeline() {
        let mut pipeline = Pipeline::parse_external(
            &[
                doc! {"$sort":{"n":1}}.into(),
                doc! {"$group":{"_id":"$g","first":{"$first":"$n"},"total":{"$sum":"$n"}}}.into(),
                doc! {"$sort":{"_id":1}}.into(),
            ],
            &Context::default(),
            true,
        )
        .unwrap();
        let mut source = VecDeque::from([
            doc! {"g":"b","n":3},
            doc! {"g":"a","n":2},
            doc! {"g":"a","n":1},
        ]);
        let mut result = Vec::new();
        loop {
            let (batch, more) = pipeline
                .page_external(1, || Ok(source.pop_front()))
                .unwrap();
            result.extend(batch);
            if !more {
                break;
            }
        }
        assert_eq!(
            result,
            vec![
                doc! {"_id":"a","first":1,"total":3},
                doc! {"_id":"b","first":3,"total":3}
            ]
        );
        let mut pipeline =
            Pipeline::parse_external(&[doc! {"$count":"n"}.into()], &Context::default(), true)
                .unwrap();
        let mut source = VecDeque::from([doc! {}, doc! {}]);
        assert_eq!(
            pipeline
                .page_external(10, || Ok(source.pop_front()))
                .unwrap(),
            (vec![doc! {"n":2}], false)
        );
    }
}
