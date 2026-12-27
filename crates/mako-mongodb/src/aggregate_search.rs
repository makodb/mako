//! Collection sources that require a specialized index. They produce
//! ordinary pipeline rows with separate per-record metadata.
use super::*;
use crate::secondary_scan::Index;

pub(super) enum Search {
    Proximity(Box<crate::geo::stage::Source>),
    Text {
        query: Box<Query>,
        sort: Option<Document>,
        skip: u64,
        limit: Option<u64>,
        cursor: Option<Box<(Index, crate::text_search::Scan)>>,
    },
}

impl Search {
    pub(super) fn text(query: Query, stages: &[Stage]) -> Self {
        // Planner failures display the sort and cardinality immediately
        // after the match, even though the pipeline owns their execution.
        let mut sort = None;
        let mut skip = 0u64;
        let mut end: Option<u64> = None;
        for (i, stage) in stages.iter().enumerate() {
            match stage {
                Stage::Sort(pattern) if i == 0 => {
                    sort = Some(pattern.diagnostic_pattern());
                    end = pattern.top;
                }
                Stage::Skip(n) => skip = skip.saturating_add(*n),
                Stage::Limit(n) => {
                    let stop = skip.saturating_add(*n);
                    end = Some(end.map_or(stop, |v| v.min(stop)));
                }
                _ => break,
            }
        }
        Self::Text {
            query: Box::new(query),
            sort,
            skip,
            limit: end.map(|v| v.saturating_sub(skip)),
            cursor: None,
        }
    }

    pub(super) fn index_id(&self) -> Option<[u8; 12]> {
        match self {
            Self::Proximity(source) => source.index_id(),
            Self::Text { cursor, .. } => cursor.as_ref().map(|cursor| cursor.0.id),
        }
    }

    pub(super) fn resolve(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        hint: &Hint,
        strict: bool,
        stages: &[Stage],
    ) -> Result<()> {
        let fresh = matches!(self, Self::Text { cursor: None, .. });
        self.resolve_projected(tx, (database, collection), hint, strict, || {
            if let Some(Stage::Transform(transform)) = stages.first() {
                if let Transform::Project(project) = transform.as_ref() {
                    if project.inclusion() && project.source_projection(true) {
                        return project.explain_pipeline().map(Some);
                    }
                }
            }
            Ok(None)
        })?;
        if fresh {
            if let (
                Self::Text {
                    cursor: Some(pair), ..
                },
                Some(Stage::Transform(t)),
            ) = (self, stages.first())
            {
                if let Transform::Project(p) = t.as_ref() {
                    if pair.1.competition.is_some() && p.inclusion() && p.source_projection(true) {
                        let mut deps = crate::expression::Dependencies::default();
                        p.clone().dependencies(&mut deps);
                        pair.1.prepare_trial(
                            tx,
                            (database, collection),
                            &pair.0,
                            p,
                            None,
                            deps.text_score,
                        )?;
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn trial_drained(&self) -> bool {
        matches!(self, Self::Text {cursor:Some(pair),..} if pair.1.trial_drained())
    }

    pub(super) fn resolve_projected(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        (database, collection): (&str, &str),
        hint: &Hint,
        strict: bool,
        projection: impl FnOnce() -> Result<Option<Document>>,
    ) -> Result<()> {
        let (query, cursor, sort, skip, limit) = match self {
            Self::Text {
                query,
                cursor,
                sort,
                skip,
                limit,
            } => (query, cursor, sort, *skip, *limit),
            Self::Proximity(source) => {
                return source.resolve(tx, database, collection, hint, strict)
            }
        };
        if cursor.is_some() {
            return Ok(());
        }
        let policy = tx.index_filter(database, collection, query, None, Vec::new, hint)?;
        let options = crate::text_search::Options {
            strict,
            hinted: hint.explicit(),
            ..Default::default()
        };
        let plan = tx
            .text_index(database, collection, query, &policy, options)
            .map_err(|err| {
                err.with_plan_context(|attempted| {
                    let projection = projection()?;
                    crate::query::PlanContext {
                        sort: sort.as_ref(),
                        projection: projection.as_ref().map(crate::query::ProjectionSpec::Bson),
                        limit,
                        skip,
                        collation: Some(&crate::collation::description()),
                        ..crate::query::PlanContext::new(database, collection, query)
                    }
                    .format_indexed(tx, attempted)
                })
                // Foreign collections get planned while the parent pipeline runs.
                .during_execution()
            })?;
        *cursor = Some(Box::new(plan));
        Ok(())
    }

    pub(super) fn validate(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<()> {
        if let Some(id) = self.index_id() {
            tx.validate_secondary_cursor(database, collection, &id)?;
        }
        if let Self::Text {
            cursor: Some(cursor),
            ..
        } = self
        {
            cursor.1.validate(tx, database, collection)?;
        }
        Ok(())
    }

    pub(super) fn next(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<Option<Value>> {
        match self {
            Self::Proximity(source) => source.next(tx),
            Self::Text { query, cursor, .. } => {
                let (index, scan) = cursor.as_deref_mut().expect("resolved text index");
                while let Some((_, document)) = scan.next(tx, database, collection, index)? {
                    if query.matches(&document)? {
                        let score = query.text_score(&document)?;
                        return Ok(Some(Value::from_document(document)?.with_text_score(score)));
                    }
                }
                Ok(None)
            }
        }
    }
}
