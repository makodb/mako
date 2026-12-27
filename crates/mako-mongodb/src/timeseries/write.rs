//! Logical write predicates and modifiers for the physical bucket namespace.
use super::{index::meta_path, Series};
use crate::{
    error::{Error, Result},
    index_modify::invalid,
    query::Query,
};
use bson::{doc, Bson, Document, FieldName};

pub(crate) struct Target {
    pub ordering: crate::collation::Collation,
    pub series: Series,
    pub generation: [u8; 12],
    pub physical: String,
}

pub(crate) fn single_update() -> Error {
    invalid("Cannot perform a non-multi update on a time-series collection")
}

fn wrong_match(meta: &str) -> Error {
    invalid(format!("Cannot perform an update or delete on a time-series collection when querying on a field that is not the metaField '{meta}'"))
}

fn wrong_update(meta: &str) -> Error {
    invalid(format!("Cannot perform an update on a time-series collection which updates a field that is not the metaField '{meta}'"))
}

fn match_path(meta: &str, name: &FieldName) -> Result<FieldName> {
    meta_path(Some(meta), name).ok_or_else(|| wrong_match(meta))
}

fn schema(meta: &str, mut schema: Document) -> Result<Document> {
    if let Ok(required) = schema.get_array_mut("required") {
        for entry in required {
            if let Some(name) = entry.as_str() {
                *entry =
                    Bson::from_string_bytes(match_path(meta, &name.into())?.as_bytes().to_vec());
            }
        }
    }
    if let Ok(props) = schema.get_document_mut("properties") {
        let mut physical = Document::new();
        for (name, v) in std::mem::take(props) {
            physical.insert(match_path(meta, &name)?, v);
        }
        *props = physical;
    }
    Ok(schema)
}

fn update_match(meta: &str, query: &Document) -> Result<Document> {
    let mut out = Document::new();
    for (name, predicate) in query {
        match name.as_str() {
            Some("$expr" | "$where") => {
                return Err(invalid(format!(
                "Cannot use {name} when performing an update or delete on a time-series collection"
            )))
            }
            Some("$jsonSchema") if predicate.as_document().is_some() => {
                out.insert(
                    name,
                    schema(meta, predicate.as_document().unwrap().clone())?,
                );
            }
            Some("$and" | "$or" | "$nor") if predicate.as_array().is_some() => {
                let mut clauses = Vec::new();
                for value in predicate.as_array().unwrap() {
                    clauses.push(match value {
                        Bson::Document(d) => Bson::Document(update_match(meta, d)?),
                        other => other.clone(),
                    });
                }
                out.insert(name, clauses);
            }
            _ if name.starts_with("$") => {
                out.insert(name, predicate.clone());
            }
            _ => {
                let path = match_path(meta, name)?;
                if let Some(ops) = predicate.as_document() {
                    for (op, v) in ops {
                        if matches!(op.as_str(), Some("$in" | "$nin" | "$all")) {
                            if let Bson::Array(items) = v {
                                for item in items {
                                    if let Bson::Document(d) = item {
                                        update_match(meta, d)?;
                                    }
                                }
                            }
                        }
                    }
                }
                out.insert(path, predicate.clone());
            }
        }
    }
    Ok(out)
}

fn modifiers(meta: &str, update: &Bson) -> Result<Bson> {
    let Bson::Document(input) = update else {
        return Err(invalid(
            "Cannot perform an update on a time-series collection using a pipeline update",
        ));
    };
    if !input.keys().next().is_some_and(|k| k.starts_with("$")) {
        return Err(invalid(
            "Cannot perform an update on a time-series collection using a replacement document",
        ));
    }
    let rename = |name: &FieldName| meta_path(Some(meta), name).ok_or_else(|| wrong_update(meta));
    let mut translated = Document::new();
    for (op, fields) in input {
        let Some(fields) = fields.as_document() else {
            translated.insert(op, fields.clone());
            continue;
        };
        let mut mapped = Document::new();
        for (name, v) in fields {
            let field = rename(name)?;
            let operand = if op == "$rename" {
                let bytes = v.as_string_bytes().ok_or_else(|| wrong_update(meta))?;
                Bson::from_string_bytes(rename(&bytes.into())?.as_bytes().to_vec())
            } else {
                v.clone()
            };
            mapped.insert(field, operand);
        }
        translated.insert(op, mapped);
    }
    Ok(Bson::Document(translated))
}

fn open_buckets(query: Document) -> Document {
    let open = doc! {"control.closed":{"$ne":true}};
    if query.is_empty() {
        open
    } else {
        doc! {"$and":[open,query]}
    }
}

impl Target {
    pub(crate) fn update(
        &self,
        multi: bool,
        upsert: bool,
        query: &Document,
        update: &Bson,
    ) -> Result<(Document, Bson)> {
        if !multi {
            return Err(single_update());
        }
        if upsert {
            return Err(invalid(
                "Cannot perform an upsert on a time-series collection",
            ));
        }
        let meta=self.series.meta.as_deref().ok_or_else(||invalid("Cannot perform an update on a time-series collection that does not have a metaField"))?;
        let predicate = update_match(meta, query)?;
        Ok((open_buckets(predicate), modifiers(meta, update)?))
    }

    pub(crate) fn hint(&self, pattern: &Document) -> Document {
        super::index::physical_key(self.series.meta.as_deref(), pattern)
    }

    pub(crate) fn delete_predicate(&self, query: &Query) -> Result<(Query, bool)> {
        let filter = super::filter::Filter {
            time: &self.series.time,
            meta: self.series.meta.as_deref(),
            span_ms: self.series.span_ms(),
            same_locale: crate::collation::matches_identifier(),
        };
        // Untranslatable expressions still run on each measurement. The
        // physical scan only has to cover every possible candidate.
        let expression = query.serialize_matcher()?;
        if let Some(meta) = filter.metadata(&expression) {
            if let Ok(mut query) = Query::parse_partial(&open_buckets(meta)) {
                query.optimize()?;
                return Ok((query, true));
            }
        }
        let mut predicate = Query::parse_partial(&open_buckets(Document::new()))?;
        if let Some(condition) = filter.candidate(&expression) {
            predicate = predicate.and(condition);
        }
        predicate.optimize()?;
        Ok((predicate, false))
    }
}
