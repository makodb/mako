//! Render the source query, after pipeline pushdown, on hint resolution failure.
use super::{Pipeline, Stage, Transform};
use crate::{
    error::Result,
    expression_value::Value,
    query::{PlanContext, ProjectionSpec, Query},
};
use bson::FieldPath;
use bson::{Bson, Document};

impl Pipeline {
    pub(super) fn source_cardinality(&self) -> (u64, Option<u64>) {
        let mut skip = 0u64;
        let mut end: Option<u64> = None;
        for stage in &self.stages[..self.source_end] {
            match stage {
                Stage::Skip(count) => skip = skip.saturating_add(*count),
                Stage::Limit(count) => {
                    let limit = skip.saturating_add(*count);
                    end = Some(end.map_or(limit, |old| old.min(limit)));
                }
                Stage::Sort(sort) => {
                    if let Some(count) = sort.top {
                        let limit = skip.saturating_add(count);
                        end = Some(end.map_or(limit, |old| old.min(limit)));
                    }
                }
                _ => (),
            }
        }
        if let Some(end) = end {
            skip = skip.min(end);
        }
        (skip, end)
    }

    pub fn hint_diagnostic(
        &mut self,
        tx: Option<&mut crate::storage::DocumentTransaction<'_>>,
        attempted: Box<[bson::FieldName]>,
        database: &str,
        collection: &str,
    ) -> Result<Vec<u8>> {
        let empty_query = Query::parse(&Document::new())?;
        let sort = self
            .source_sort
            .and_then(|position| match &self.stages[position] {
                Stage::Sort(sort) => sort.index_pattern(),
                _ => None,
            })
            .map(|sort| {
                sort.fields
                    .iter()
                    .map(|(path, ascending)| {
                        (
                            path.join_names("."),
                            Bson::Int32(if *ascending { 1 } else { -1 }),
                        )
                    })
                    .collect::<Document>()
            });
        let (skip, end) = self.source_cardinality();
        let dependency_projection = if self.source_projection.is_some() {
            let mut dependencies = crate::expression::Dependencies::default();
            super::plan::residual_dependencies(
                &mut self.stages[self.source_end..],
                &mut dependencies,
            );
            if dependencies.whole || dependencies.paths.is_empty() {
                None
            } else {
                let mut spec: Document = dependencies
                    .paths
                    .into_iter()
                    .map(|path| (path.join_names("."), Bson::Int32(1)))
                    .collect();
                if !spec.contains_key("_id") {
                    spec.insert("_id", 0);
                }
                Some(spec)
            }
        } else {
            None
        };
        let projection: Option<Value> = if dependency_projection.is_none() {
            self.stages[..self.source_end]
                .iter()
                .rev()
                .find_map(|stage| {
                    if let Stage::Transform(transform) = stage {
                        if let Transform::Project(projection) = transform.as_ref() {
                            return Some(projection.diagnostic_spec());
                        }
                    }
                    None
                })
                .transpose()?
        } else {
            None
        };
        let query = match self.stages.first() {
            Some(Stage::Match(query)) if self.source_end != 0 => query,
            _ => &empty_query,
        };
        let collation = crate::collation::description();
        let context = PlanContext {
            skip,
            limit: end.map(|end| end.saturating_sub(skip)),
            sort: sort.as_ref(),
            projection: dependency_projection
                .as_ref()
                .map(ProjectionSpec::Bson)
                .or_else(|| projection.as_ref().map(ProjectionSpec::Shared)),
            collation: Some(&collation),
            ..PlanContext::new(database, collection, query)
        };
        match tx {
            Some(tx) => context.format_indexed(tx, attempted),
            None => context.format(),
        }
    }
}
