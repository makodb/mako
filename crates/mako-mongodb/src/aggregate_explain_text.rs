//! A $text cursor can feed a query projection, a native group or the
//! streaming pipeline. Any of those consumers may require term scores.
use super::*;
use crate::expression::Dependencies;

impl Pipeline {
    pub(super) fn text_plan(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        hint: &Hint,
        request: &Request,
    ) -> Result<Plan> {
        let mut search = self.search.take().unwrap();
        let search::Search::Text { query, .. } = &search else {
            unreachable!("text cursor")
        };
        let mut deps = Dependencies::default();
        plan::residual_dependencies(&mut self.stages, &mut deps);
        let scored = deps.text_score;
        let source = plan::SourcePlan::build(&mut self.stages)?;
        self.source_end = source.end;
        self.source_sort = source.sort;
        self.source_materialized = source.materialized;
        self.source_metadata = source.metadata;
        self.source_batch = source::SourceBatch::new(source.empty && !scored);
        let mut tail = Dependencies::default();
        plan::residual_dependencies(&mut self.stages[self.source_end..], &mut tail);
        if !tail.text_score {
            self.source_projection = source.projection;
            self.prepare_explain_projection()?;
        }
        // A group clears the input metadata. Reading it later still
        // requires the classic stage but no score on the input cursor.
        let mut later = Dependencies::default();
        if let Some(i) = self
            .stages
            .iter()
            .position(|s| matches!(s, Stage::Group(_) | Stage::Count { .. }))
        {
            plan::residual_dependencies(&mut self.stages[i + 1..], &mut later);
        }
        if !scored && !later.text_score {
            for stage in &self.stages[self.source_end..] {
                match stage {
                    Stage::Group(group) if !group.requires_classic() => {
                        self.native_stage_count += 1
                    }
                    Stage::Count { .. } => {
                        self.native_stage_count += 1;
                        break;
                    }
                    _ => break,
                }
            }
            self.extend_native_prefix(tx, ns.0)?;
        }
        let (skip, end) = self.source_cardinality();
        let (projection, sort) = self.take_operations();
        if projection.is_some() {
            if let Some(sort) = &sort {
                for path in sort.diagnostic_pattern().keys() {
                    if path.starts_with("$computed") {
                        crate::expression::field_path(path.as_bytes())?;
                    }
                }
            }
        }
        let mut source = Source::eof();
        let mut projection = self.cursor_projection(
            projection,
            &mut source,
            query,
            false,
            sort.as_deref().filter(|_| end.is_none() && !scored),
        )?;
        search
            .resolve_projected(tx, ns, hint, self.api_strict, || {
                Ok(projection.as_ref().map(|p| p.spec.clone()))
            })
            .map_err(Error::before_execution)?;
        let search::Search::Text {
            mut query,
            cursor: Some(cursor),
            ..
        } = search
        else {
            unreachable!("resolved text cursor")
        };
        let (index, scan) = *cursor;
        let access = text_or::TextSource {
            index,
            scan,
            scored,
            native: self.native_stage_count != 0,
            deadline: request.deadline,
        }
        .access(
            &mut query,
            &mut projection,
            sort.as_deref(),
            matches!(self.source_batch, source::SourceBatch::Empty { .. }),
        )?;
        Ok(Plan {
            access,
            source,
            query: *query,
            projection,
            skip,
            skip_keys: 0,
            limit: end.filter(|_| sort.is_none()).map(|n| n - skip),
            sort,
            sort_from_keys: false,
        })
    }
}
