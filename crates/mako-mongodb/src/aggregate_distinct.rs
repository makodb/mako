//! A leading key-only group or a group of uniform $first/$last values can
//! seek past the remaining records of a class. A compound key may have
//! leading equality fields, but no varying field before the group key.
use super::{secondary::Choice, *};
use crate::{
    distinct::seek::{Cursor, Distinct},
    expression::Dependencies,
    secondary_bounds,
    secondary_scan::{index_order, Index},
    sort::Sort,
};
use bson::FieldName;

struct Selection<'a> {
    key: FieldName,
    last: bool,
    sort: Option<&'a Sort>,
    query: &'a Query,
}

impl Pipeline {
    pub(super) fn distinct_scan(
        &self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        query: &Query,
        choice: &Choice,
        hint: &Hint,
    ) -> Result<Option<Cursor>> {
        let Some(Stage::Group(group)) = self.stages.get(self.source_end) else {
            return Ok(None);
        };
        let Some((key, last)) = group.distinct_key() else {
            return Ok(None);
        };
        // Numeric expression components map over document fields. Seeking
        // one row per positional key can return duplicate group keys.
        if crate::index_key::positional_path(key.as_bytes())
            || choice.filtered
            || choice.competition.is_some()
            || self.source_metadata.requested()
            || query.trivially_false()
            || hint.natural_direction()?.is_some()
            || !crate::collation::simple()
        {
            return Ok(None);
        }
        let mut sort = None;
        for op in &self.stages[..self.source_end] {
            match op {
                Stage::Match(_) => (),
                Stage::Sort(order) if order.top.is_none() && sort.is_none() => {
                    let Some(pattern) = order.index_pattern() else {
                        return Ok(None);
                    };
                    sort = Some(pattern);
                }
                _ => return Ok(None),
            }
        }
        let selection = Selection {
            key,
            last,
            sort,
            query,
        };
        let candidate =
            if selection.key == "_id" && !hint.secondary() && !tx.record_layout(ns.0, ns.1)?.1 {
                selection.identifier()?
            } else if choice.explicit {
                match &choice.index {
                    Some(index) => selection.secondary(index.clone())?,
                    None => None,
                }
            } else {
                let mut candidates = tx.ordered_read_indexes(ns.0, ns.1)?;
                // Prefer a short key for a bare group when more than one
                // leading index has the requested field.
                candidates.sort_by_key(|index| index.spec.get_document("key").unwrap().len());
                let mut selected = None;
                for index in candidates {
                    selected = selection.secondary(index)?;
                    if selected.is_some() {
                        break;
                    }
                }
                selected
            };
        Ok(candidate)
    }

    pub(super) fn describe_distinct_scan(
        &mut self,
        scan: Cursor,
        query: &Query,
    ) -> Result<Distinct> {
        let Stage::Group(group) = &mut self.stages[self.source_end] else {
            unreachable!()
        };
        let fields = scan.fields(query)?;
        let mut deps = Dependencies::default();
        group.dependencies(&mut deps);
        let mut projection = Document::new();
        if !deps.whole {
            for path in crate::projection::Projection::from_dependencies(deps)?.cache_fields() {
                projection.insert(path, 1);
            }
        }
        let keys = fields.get_document("keyPattern").unwrap();
        let fetch = projection.is_empty() || !projection.keys().all(|name| keys.contains_key(name));
        let transform = if projection.is_empty()
            || fetch && (self.source_sort.is_some() || !query.match_all())
        {
            None
        } else {
            if !projection.contains_key("_id") {
                projection.insert("_id", 0);
            }
            Some(projection)
        };
        Ok(Distinct {
            scan,
            fields,
            transform,
            fetch,
        })
    }
}

impl Selection<'_> {
    fn bare(&self) -> bool {
        self.sort.is_none() && self.query.match_all()
    }

    fn identifier(&self) -> Result<Option<Cursor>> {
        if !crate::collation::matches_identifier()
            || !(self.query.match_all() || self.query.count_identifier_exact())
        {
            return Ok(None);
        }
        let descending = match self.sort {
            Some(sort) if sort.sorts_identifier() => !sort.fields[0].1,
            Some(_) => return Ok(None),
            None => false,
        };
        let reverse = descending ^ (self.last && !self.bare());
        let bounds = self.query.identifier_bounds()?;
        Ok(Some(Cursor::identifier(
            bounds.unwrap_or_else(crate::index_bounds::Bounds::all),
            reverse,
        )))
    }

    fn secondary(&self, index: Index) -> Result<Option<Cursor>> {
        if index.dedup()
            || index.wildcard.is_some()
            || index.spec.get_bool("sparse") == Ok(true)
            || index.spec.contains_key("partialFilterExpression")
            || !crate::collation::matches_index(&index.spec)
            || index
                .spec
                .get_document("key")
                .unwrap()
                .values()
                .any(|v| matches!(v, Bson::String(_)))
        {
            return Ok(None);
        }
        let Some(field) = index
            .spec
            .get_document("key")
            .unwrap()
            .keys()
            .position(|name| name == &self.key)
        else {
            return Ok(None);
        };
        let plan = secondary_bounds::Plan::new(&index, self.query)?;
        if !plan.components[..field]
            .iter()
            .all(|c| c.logical.is_point())
            || !self.query.distinct_secondary_exact(&plan, &index)?
        {
            return Ok(None);
        }
        let descending = match self.sort {
            Some(sort) => {
                let Some(reverse) = index_order(&index, sort, &plan)? else {
                    return Ok(None);
                };
                reverse
            }
            None => false,
        };
        // The simple, unfiltered planner starts at the first index key
        // even for $last. The general planner can flip an ordered scan.
        let reverse = descending ^ (self.last && !self.bare());
        Ok(Some(Cursor::secondary(
            Box::new(index),
            plan,
            field,
            reverse,
        )))
    }
}
