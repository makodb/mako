//! Metadata available to a source projection differs from the metadata on
//! the stream that leaves the query executor. In particular the record id
//! belongs to a live record, not to a projected aggregation document.
use super::{sorting::Sorting, Stage};
use crate::{
    error::{Error, Result},
    expression::Dependencies,
    expression_value::{Data, Value},
    sort::Sort,
};
use bson::{Bson, Document};
use std::sync::Arc;

#[derive(Clone, Default)]
pub(crate) struct Metadata {
    pub record_id: bool,
    pub clustered: bool,
    pub index_key: bool,
    pub sort_key: bool,
    // Trial executors project their own results before the pipeline sees them.
    trial_sort: Option<Arc<Sort>>,
}

impl Metadata {
    pub(super) fn plan(
        stages: &[Stage],
        dependencies: &Dependencies,
        pushed: bool,
        sort: Option<usize>,
    ) -> Self {
        let sort_key = dependencies.sort_key;
        let trial_sort = sort.filter(|_| sort_key).and_then(|i| match &stages[i] {
            Stage::Sort(stage) => stage.index_pattern().cloned().map(Arc::new),
            _ => unreachable!(),
        });
        Self {
            record_id: pushed && dependencies.record_id,
            clustered: false,
            index_key: dependencies.index_key,
            sort_key,
            trial_sort,
        }
    }

    pub(super) fn validate(dependencies: &Dependencies) -> Result<()> {
        if dependencies.sort_key {
            return Err(
                Error::bad_value("cannot use sortKey $meta projection without a sort")
                    .with_context(
                    "Failed to determine whether query system can provide a DISTINCT_SCAN grouping",
                ),
            );
        }
        Ok(())
    }

    pub(super) fn requested(&self) -> bool {
        self.record_id || self.index_key || self.sort_key
    }

    pub(crate) fn input(
        &self,
        document: Document,
        id: Option<i64>,
        key: Option<Document>,
        identifier: bool,
    ) -> Result<Value> {
        let key = if self.index_key && identifier && !self.clustered {
            document
                .get("_id")
                .map(crate::collation::identifier_key)
                .transpose()?
        } else {
            key
        };
        let record_id = if self.record_id {
            crate::clustered::record_id::metadata(&document, id, self.clustered)?
        } else {
            None
        };
        let mut row = Value::from_document(document)?;
        if let Some(id) = record_id {
            row = row.with_record_id(id);
        }
        if let Some(key) = key {
            row = row.with_index_key(Value::from_document(key)?);
        }
        if self.sort_key && self.trial_sort.is_none() {
            row = row.with_sort_key(Value::array(Vec::new()));
        }
        Ok(row)
    }

    pub(crate) fn trial_input(
        &self,
        document: Document,
        id: Option<i64>,
        key: Option<Document>,
    ) -> Result<Value> {
        let sorted = self
            .trial_sort
            .as_ref()
            .map(|sort| sort.key(&document))
            .transpose()?;
        // An identifier trial takes its key from the fetched document. A
        // secondary trial passes the exact multikey entry that matched.
        let identifier = key.is_none();
        let row = self.input(document, id, key, identifier)?;
        if let Some(key) = sorted {
            let key = key
                .into_iter()
                .map(Value::from_bson)
                .collect::<Result<Vec<_>>>()?;
            self.sorted(row, &key)
        } else {
            Ok(row)
        }
    }

    pub(super) fn ordered(&self, row: Value, sort: &Sorting) -> Result<Value> {
        if !self.sort_key {
            return Ok(row);
        }
        let key = sort.key(&row)?;
        self.sorted(row, &key)
    }

    pub(super) fn sorted(&self, row: Value, key: &[Value]) -> Result<Value> {
        if !self.sort_key {
            return Ok(row);
        }
        let key = key
            .iter()
            .map(|value| match value.data() {
                Data::Scalar(Bson::Undefined) => Ok(Value::null()),
                _ if !crate::collation::simple() => {
                    let item = value.materialize(crate::expression::MAX_RESULT_BYTES)?;
                    Value::from_bson(crate::collation::comparison_value(&item)?)
                }
                _ => Ok(value.clone()),
            })
            .collect::<Result<_>>()?;
        Ok(row.with_sort_key(Value::array(key)))
    }
}
