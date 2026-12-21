//! Reciprocal rank fusion for independent local selection pipelines.
//! Use the facet executor to share bounded input batches. Each output
//! carries its score as row metadata, separate from stored document fields.
use super::facet::Facet;
use crate::{
    arithmetic::as_double,
    error::{Error, Result},
    expression::Context,
    expression_value::{Data, Value},
};
use bson::{doc, Bson, Document};
use std::collections::BTreeMap;

pub(super) struct Fusion {
    pub(super) branches: Facet,
    pub(super) details: bool,
    spec: Document,
    weights: Vec<f64>,
    complete: Option<Value>,
    output: std::vec::IntoIter<Value>,
}

fn bad(reason: &str) -> Error {
    Error::bad_value(format!("Invalid $rankFusion: {reason}"))
}

fn fields<'a>(argument: &'a Bson, allowed: &[&str]) -> Result<&'a Document> {
    let object = argument
        .as_document()
        .ok_or_else(|| bad("expected an object"))?;
    if object
        .keys()
        .any(|k| !k.as_str().is_some_and(|s| allowed.contains(&s)))
    {
        return Err(bad("unknown option"));
    }
    Ok(object)
}

impl Fusion {
    pub(super) fn parse(argument: &Bson, context: &Context, allow_disk: bool) -> Result<Self> {
        let spec = fields(argument, &["input", "combination", "scoreDetails"])?;
        let input = fields(
            spec.get("input").ok_or_else(|| bad("input is required"))?,
            &["pipelines"],
        )?;
        let pipelines = input
            .get("pipelines")
            .ok_or_else(|| bad("input.pipelines is required"))?;
        let selections = pipelines
            .as_document()
            .filter(|m| !m.is_empty())
            .ok_or_else(|| bad("expected at least one pipeline"))?;
        let details = match spec.get("scoreDetails") {
            Some(Bson::Boolean(value)) => *value,
            None => false,
            _ => return Err(bad("scoreDetails must be a boolean")),
        };
        let weights = spec
            .get("combination")
            .map(|combination| fields(combination, &["weights"]))
            .transpose()?
            .and_then(|obj| obj.get("weights"))
            .map(|v| {
                v.as_document()
                    .ok_or_else(|| bad("weights must be an object"))
            })
            .transpose()?;
        if weights.is_some_and(|w| w.keys().any(|name| !selections.contains_key(name))) {
            return Err(bad("unknown input pipeline in weights"));
        }
        let mut factors = Vec::with_capacity(selections.len());
        for (name, pipeline) in selections {
            let Some(name) = name.as_str() else {
                return Err(bad("pipeline names must be valid UTF-8"));
            };
            if name.is_empty() || name.starts_with('$') || name.contains(['.', '\0']) {
                return Err(bad("invalid pipeline name"));
            }
            let factor = weights
                .and_then(|w| w.get(name))
                .map(|w| {
                    as_double(w)
                        .filter(|v| v.is_finite() && *v >= 0.)
                        .ok_or_else(|| bad("weights must be finite nonnegative numbers"))
                })
                .transpose()?
                .unwrap_or(1.);
            factors.push(factor);
            let mut ranked = false;
            for stage in pipeline
                .as_array()
                .ok_or_else(|| bad("expected a pipeline array"))?
            {
                let kind = stage
                    .as_document()
                    .filter(|s| s.len() == 1)
                    .and_then(|s| s.keys().next()?.as_str());
                match kind {
                    Some("$sort") => ranked = true,
                    Some("$match" | "$skip" | "$limit" | "$sample") => (),
                    Some("$search" | "$vectorSearch") => {
                        return Err(crate::deployment_stage::search_disabled(false))
                    }
                    _ => return Err(bad("only selection and ordering stages are permitted")),
                }
            }
            if !ranked {
                return Err(bad("a local input pipeline must contain a sort"));
            }
        }
        Ok(Self {
            branches: Facet::parse(pipelines, context, allow_disk, true)?,
            details,
            weights: factors,
            spec: spec.clone(),
            complete: None,
            output: Vec::new().into_iter(),
        })
    }

    pub(super) fn describe(&self) -> Document {
        doc! {"$rankFusion": &self.spec}
    }

    pub(super) fn push(&mut self, row: Value) -> Result<()> {
        if self.complete.is_none() {
            self.complete = self.branches.push(row, None)?;
        }
        Ok(())
    }

    pub(super) fn finish(&mut self) -> Result<()> {
        self.branches.finish(None)?;
        if let Some(groups) = self.complete.take().or_else(|| self.branches.next()) {
            self.output =
                combine(&groups, &self.weights, self.details, 100 * 1024 * 1024)?.into_iter();
        }
        self.branches.clear();
        Ok(())
    }

    pub(super) fn next(&mut self) -> Option<Value> {
        self.output.next()
    }

    pub(super) fn clear(&mut self) {
        self.branches.clear();
        self.complete = None;
        self.output = Vec::new().into_iter();
    }
}

struct Entry {
    row: Value,
    score: f64,
    last_branch: Option<usize>,
    details: Vec<Value>,
}

fn combine(
    groups: &Value,
    weights: &[f64],
    include_details: bool,
    limit: usize,
) -> Result<Vec<Value>> {
    let Data::Object { fields, .. } = groups.data() else {
        return Err(bad("expected named selection results"));
    };
    if weights.len() != fields.len() {
        return Err(bad("inconsistent branch count"));
    }
    let mut ranked = BTreeMap::new();
    let mut memory = 0usize;
    for (branch, ((name, selection), weight)) in fields.iter().zip(weights).enumerate() {
        let Data::Array(rows) = selection.data() else {
            return Err(bad("expected selection array"));
        };
        for (offset, row) in rows.iter().enumerate() {
            crate::session_cache::check_interrupt()?;
            let id = row
                .get("_id")
                .ok_or_else(|| bad("each input must have an _id"))?;
            let key = crate::ordered_key::encode(&id.materialize(crate::MAX_BSON_BYTES)?)?;
            let key_bytes = key.len();
            let entry = ranked.entry(key).or_insert_with(|| {
                memory = memory
                    .saturating_add(std::mem::size_of::<Entry>())
                    .saturating_add(key_bytes)
                    .saturating_add(row.memory());
                Entry {
                    row: row.clone(),
                    score: 0.,
                    last_branch: None,
                    details: Vec::new(),
                }
            });
            if entry.last_branch == Some(branch) {
                continue;
            }
            entry.last_branch = Some(branch);
            let rank = offset + 1;
            entry.score += weight / (60 + rank) as f64;
            if include_details {
                let detail = Value::from_document(doc! {
                    "inputPipelineName": name.as_str().ok_or_else(|| bad("invalid branch name"))?, "rank": rank as i64,
                    "weight": *weight, "details": []
                })?;
                memory = memory.saturating_add(detail.memory());
                entry.details.push(detail);
            }
            if memory > limit {
                return Err(Error::new(
                    292,
                    "QueryExceededMemoryLimitNoDiskUseAllowed",
                    "$rankFusion results exceed the in-memory limit",
                ));
            }
        }
    }
    let mut entries: Vec<_> = ranked.into_values().collect();
    entries.sort_by(|a, b| b.score.total_cmp(&a.score));
    entries
        .into_iter()
        .map(|e| {
            crate::session_cache::check_interrupt()?;
            let details = if include_details {
                Some(Value::object(vec![
                    ("value".into(), Value::from_bson(Bson::Double(e.score))?),
                    (
                        "description".into(),
                        Value::from_bson(Bson::String("Reciprocal rank fusion".into()))?,
                    ),
                    ("details".into(), Value::array(e.details)),
                ]))
            } else {
                None
            };
            Ok(e.row.with_fusion(e.score, details))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expression_value::storage::Rows;
    use bson::bson;

    #[test]
    fn local_fusion_validates_input_before_any_data() {
        for spec in [
            bson!({"input":{"pipelines":{}}}),
            bson!({"input":{"pipelines":{"bad.branch":[{"$sort":{"x":1}}]}}}),
            bson!({"input":{"pipelines":{"unranked":[{"$match":{}}]}}}),
            bson!({"input":{"pipelines":{"a":[{"$sort":{"x":1}},{"$project":{"x":1}}]}}}),
            bson!({"input":{"pipelines":{"a":[{"$sort":{"x":1}}]}}, "combination":{"weights":{"a":-1}}}),
            bson!({"input":{"pipelines":{"a":[{"$sort":{"x":1}}]}}, "combination":{"weights":{"b":1}}}),
        ] {
            assert!(Fusion::parse(&spec, &Context::default(), false).is_err());
        }
    }

    #[test]
    fn local_fusion_keeps_metadata_out_of_bson_and_in_row_storage() {
        let input =
            Value::from_document(doc! {"a":[{"_id":1},{"_id":2}], "b":[{"_id":2},{"_id":3}]})
                .unwrap();
        let rows = combine(&input, &[2., 1.], true, 1 << 20).unwrap();
        assert_eq!(rows.len(), 3);
        let best = &rows[0];
        assert_eq!(best.materialize(1024).unwrap(), bson!({"_id":2}));
        let mut storage = Rows::new();
        let stored = storage.push(best).unwrap();
        let restored = storage.take(stored).unwrap();
        let (score, details) = restored.fusion().unwrap();
        assert_eq!(*score, 2. / 62. + 1. / 61.);
        let details = details.as_ref().unwrap().materialize(1024).unwrap();
        let branches = details.as_document().unwrap().get_array("details").unwrap();
        assert_eq!(branches.len(), 2);
        assert_eq!(branches[0].as_document().unwrap().get_i64("rank"), Ok(2));
        assert_eq!(branches[1].as_document().unwrap().get_i64("rank"), Ok(1));
    }

    #[test]
    fn local_fusion_charges_memory_and_preserves_zero_weight_members() {
        let groups = Value::from_document(doc! {"x":[{"_id":1}],"y":[{"_id":2}]}).unwrap();
        assert!(matches!(combine(&groups, &[1., 0.], false, 1), Err(e) if e.code == 292));
        let rows = combine(&groups, &[1., 0.], false, 1 << 20).unwrap();
        assert_eq!(rows.len(), 2);
        let (score, details) = rows[1].fusion().unwrap();
        assert_eq!(*score, 0.);
        assert!(details.is_none());
    }
}
