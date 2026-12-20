//! Collectionless sources share pipeline transforms, spill state and batching.
//! The producer is called only when execution actually needs another row.
use super::*;

pub(super) enum Input {
    Value(Value),
    Pause,
    End,
}

impl Pipeline {
    // Change streams allow only transforms that produce zero or one row.
    // Pause after the event so today's empty batch never closes the source.
    pub(crate) fn transform_change(&mut self, event: Document) -> Result<Option<Document>> {
        let mut input = Some(Value::from_document(event)?);
        let (rows, _, _) = self.page_external_input(
            1,
            || Ok(input.take().map_or(Input::Pause, Input::Value)),
            None,
            false,
        )?;
        Ok(rows.documents().pop())
    }

    pub fn page_external(
        &mut self,
        limit: usize,
        next: impl FnMut() -> Result<Option<Document>>,
    ) -> Result<(Vec<Document>, bool)> {
        let mut next = next;
        let (rows, more) = self.page_external_mode(
            limit,
            || next()?.map(Value::from_document).transpose(),
            None,
            false,
        )?;
        Ok((rows.documents(), more))
    }

    pub(crate) fn needs_input(&self) -> bool {
        !self.source_done && !self.done
    }

    pub fn page_document_source(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        limit: usize,
        next: impl FnMut() -> Result<Option<Value>>,
    ) -> Result<(Vec<Document>, bool)> {
        let (rows, more) = self.page_external_mode(limit, next, Some((tx, database)), false)?;
        Ok((rows.documents(), more))
    }

    pub(super) fn page_external_values(
        &mut self,
        next: impl FnMut() -> Result<Option<Value>>,
        storage: Option<(&mut DocumentTransaction<'_>, &str)>,
    ) -> Result<(Vec<Value>, bool)> {
        let (rows, more) = self.page_external_mode(1, next, storage, true)?;
        Ok((rows.values(), more))
    }

    fn page_external_mode(
        &mut self,
        limit: usize,
        mut next: impl FnMut() -> Result<Option<Value>>,
        storage: Option<(&mut DocumentTransaction<'_>, &str)>,
        internal: bool,
    ) -> Result<(Rows, bool)> {
        let (rows, more, paused) = self.page_external_input(
            limit,
            || Ok(next()?.map_or(Input::End, Input::Value)),
            storage,
            internal,
        )?;
        debug_assert!(!paused);
        Ok((rows, more))
    }

    pub(super) fn page_facet_values(
        &mut self,
        next: impl FnMut() -> Result<Input>,
        storage: Option<(&mut DocumentTransaction<'_>, &str)>,
    ) -> Result<(Vec<Value>, bool, bool)> {
        let (rows, more, paused) = self.page_external_input(1, next, storage, true)?;
        Ok((rows.values(), more, paused))
    }

    fn page_external_input(
        &mut self,
        limit: usize,
        mut next: impl FnMut() -> Result<Input>,
        mut storage: Option<(&mut DocumentTransaction<'_>, &str)>,
        internal: bool,
    ) -> Result<(Rows, bool, bool)> {
        let first = std::mem::replace(&mut self.first, false);
        if first {
            for stage in &self.stages {
                if let Stage::Group(group) = stage {
                    group.validate_open()?;
                }
            }
        }
        if limit == 0 {
            return Ok((Rows::new(internal), !self.done, false));
        }
        let mut batch = Batch {
            rows: Rows::new(internal),
            budget: crate::cursor_batch::Budget::aggregate(first),
            limit,
        };
        if let Some(value) = self.pending.take() {
            self.emit(value, &mut batch)?;
        }
        if batch.full() {
            let (rows, more) = self.full_batch(batch, first);
            return Ok((rows, more, false));
        }
        while !self.source_done {
            crate::session_cache::check_interrupt()?;
            let (start, value) =
                match self.next_expansion(storage.as_mut().map(|(tx, db)| (&mut **tx, *db)))? {
                    Some(expansion) => expansion,
                    None => {
                        if let Some(cutoff) = self.cutoff {
                            self.close_source(cutoff + 1);
                            break;
                        }
                        match next()? {
                            Input::Value(value) => (0, value),
                            Input::Pause => return Ok((batch.rows, true, true)),
                            Input::End => {
                                self.close_source(0);
                                break;
                            }
                        }
                    }
                };
            if let Some(value) = self.apply_with_storage(
                value,
                start,
                storage.as_mut().map(|(tx, db)| (&mut **tx, *db)),
            )? {
                self.emit(value, &mut batch)?;
            }
            if batch.full() || self.pending.is_some() {
                let (rows, more) = self.full_batch(batch, first);
                return Ok((rows, more, false));
            }
        }
        self.finish_batch(batch, first, storage)
            .map(|(rows, more)| (rows, more, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::doc;
    use std::collections::VecDeque;

    #[test]
    fn foreign_cache_distinguishes_prefix_eof_from_suffix_disposal() {
        for (values, correlated, complete) in [
            (
                vec![
                    doc! {"$limit":1}.into(),
                    doc! {"$project":{"x":1,"outer":"$$outer"}}.into(),
                ],
                vec![false, true],
                true,
            ),
            (
                vec![
                    doc! {"$set":{"extra":42}}.into(),
                    doc! {"$match":{"$expr":{"$eq":["$extra","$$outer"]}}}.into(),
                    doc! {"$limit":1}.into(),
                ],
                vec![false, true, false],
                false,
            ),
        ] {
            let mut context = Context::default();
            context.bind_lookup(
                &"outer".into(),
                Some(Value::from_bson(Bson::Int32(42)).unwrap()),
            );
            let mut cache = source::LookupInputCache::default();
            for iteration in 0..2 {
                let stages = Pipeline::parse_stages(&values, &context, true, false).unwrap();
                let mut pipeline = Pipeline::from_stages_cached(
                    stages,
                    &Hint::None,
                    false,
                    0,
                    Some((correlated.clone(), cache)),
                    &["outer".into()],
                    None,
                )
                .unwrap();
                let mut reads = 0;
                let mut outputs = 0;
                loop {
                    let (rows, more) = pipeline
                        .page_external_values(
                            || {
                                reads += 1;
                                Ok(Some(Value::from_document(doc! {"x":iteration}).unwrap()))
                            },
                            None,
                        )
                        .unwrap();
                    outputs += rows.len();
                    if !more {
                        break;
                    }
                }
                assert_eq!(outputs, 1);
                assert_eq!(reads, usize::from(iteration == 0 || !complete));
                cache = pipeline.lookup_input_cache.take().unwrap();
                assert_eq!(cache.ready(), complete);
                assert_eq!(cache.abandoned(), !complete);
            }
        }
    }

    #[test]
    fn foreign_output_keeps_large_shared_values_until_client_serialization() {
        let payload = Value::from_bson(Bson::String("x".repeat(1024 * 1024))).unwrap();
        let value = Value::object(
            (0..32)
                .map(|i| (format!("p{i}").into(), payload.clone()))
                .collect(),
        );
        assert!(value.bytes() > crate::expression::MAX_RESULT_BYTES);
        let mut pipeline = Pipeline::parse_external(&[], &Context::default(), true).unwrap();
        let (rows, more) = pipeline
            .page_external_values(|| Ok(Some(value.clone())), None)
            .unwrap();
        assert!(more);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].identity(), value.identity());
        let mut pipeline = Pipeline::parse_external(&[], &Context::default(), true).unwrap();
        assert!(pipeline
            .page_external_mode(1, || Ok(Some(value.clone())), None, false)
            .is_err());
    }

    #[test]
    fn documents_limits_and_skips_precede_root_validation() {
        for (stages, values, reads) in [
            (
                vec![doc! {"$limit":1}.into()],
                vec![doc! {"x":1}.into(), Bson::Int32(7)],
                1,
            ),
            (
                vec![doc! {"$skip":1}.into()],
                vec![Bson::Int32(7), doc! {"x":1}.into()],
                2,
            ),
        ] {
            let mut pipeline =
                Pipeline::parse_documents(&stages, &Context::default(), true, None).unwrap();
            let mut source = values.into_iter();
            let mut consumed = 0;
            let mut rows = Vec::new();
            loop {
                let (batch, more) = pipeline
                    .page_external_values(
                        || {
                            source
                                .next()
                                .map(|value| {
                                    consumed += 1;
                                    Ok(Value::object(vec![(
                                        "_tempDocumentsField".into(),
                                        Value::from_bson(value)?,
                                    )]))
                                })
                                .transpose()
                        },
                        None,
                    )
                    .unwrap();
                rows.extend(batch);
                if !more {
                    break;
                }
            }
            assert_eq!(consumed, reads);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].materialize(1024).unwrap(), doc! {"x":1}.into());
        }
    }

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
