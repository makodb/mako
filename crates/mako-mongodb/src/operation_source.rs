//! The $currentOp source snapshots live operation and cursor ownership on its
//! first read. A zero initial batch therefore observes the later getMore.
use crate::{
    document::Engine,
    error::{Error, Result},
    operation::Registry,
    request_fields::Fields,
};
use bson::{Bson, Document};
use std::{
    collections::{HashSet, VecDeque},
    sync::{Arc, Weak},
};

/// Borrow only source-option objects. Other duplicate BSON fields retain the
/// existing wire validation until their own ordered parsers support them.
pub(crate) fn raw_options(raw: &bson::RawDocument) -> Result<Vec<(usize, &bson::RawDocument)>> {
    let mut result = Vec::new();
    if let Ok(pipeline) = raw.get_array("pipeline") {
        for (index, stage) in pipeline.into_iter().enumerate() {
            let stage = stage.map_err(|error| Error::bad_value(error.to_string()))?;
            if let Some(stage) = stage.as_document() {
                if let Ok(options) = stage.get_document("$currentOp") {
                    result.push((index, options));
                }
            }
        }
    }
    Ok(result)
}

#[derive(Default)]
pub(crate) struct Options {
    all_users: bool,
    local_ops: bool,
    idle_connections: bool,
    idle_cursors: bool,
    pub truncate: bool,
}

impl Options {
    pub fn preliminary(operand: &Bson, raw: Option<&bson::RawDocument>) -> Result<()> {
        let spec = operand.as_document().ok_or_else(|| {
            Error::new(
                14,
                "TypeMismatch",
                format!(
                    "$currentOp options must be specified in an object, but found: {}",
                    crate::command::bson_type_name(operand)
                ),
            )
        })?;
        let fields = match raw {
            Some(raw) => Fields::raw(raw)?,
            None => Fields::borrowed(spec),
        };
        for field in &fields.0 {
            let (name, value) = (&field.name, field.value.as_ref());
            if matches!(name.as_str(), Some("allUsers") | Some("localOps"))
                && !matches!(value, Bson::Boolean(_))
            {
                return Err(Error::new(14,"TypeMismatch",format!("The '{name}' parameter of the $currentOp stage must be a boolean value, but found: {}",crate::command::bson_type_name(value))));
            }
        }
        Ok(())
    }

    pub fn parse(
        operand: &Bson,
        raw: Option<&bson::RawDocument>,
        database: &str,
        collection: Option<&str>,
    ) -> Result<Self> {
        Self::preliminary(operand, raw)?;
        if database != "admin" || collection.is_some() {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                "$currentOp must be run against the 'admin' database with {aggregate: 1}",
            ));
        }
        let spec = operand.as_document().expect("validated operation source");
        let fields = match raw {
            Some(raw) => Fields::raw(raw)?,
            None => Fields::borrowed(spec),
        };
        let mut seen = HashSet::new();
        for field in &fields.0 {
            let (name, value) = (&field.name, field.value.as_ref());
            if ![
                "allUsers",
                "idleConnections",
                "idleCursors",
                "idleSessions",
                "localOps",
                "backtrace",
                "truncateOps",
                "targetAllNodes",
            ]
            .iter()
            .any(|allowed| name.as_bytes() == allowed.as_bytes())
            {
                return Err(Error::new(
                    40415,
                    "IDLUnknownField",
                    format!("BSON field '$currentOp.{name}' is an unknown field."),
                ));
            }
            field.check_duplicate(&mut seen, "$currentOp")?;
            if !matches!(value, Bson::Boolean(_)) {
                return Err(Error::new(
                    14,
                    "TypeMismatch",
                    format!(
                        "Field '{name}' should be a boolean value, but found: {}",
                        crate::command::bson_type_name(value)
                    ),
                ));
            }
        }
        if spec.get_bool("targetAllNodes") == Ok(true) {
            if spec.get_bool("localOps") == Ok(true) {
                return Err(Error::new(9,"FailedToParse","The 'localOps' parameter of the $currentOp stage cannot be true when 'targetAllNodes' is also true"));
            }
            return Err(Error::new(
                9,
                "FailedToParse",
                "$currentOp supports targetAllNodes parameter only for sharded clusters",
            ));
        }
        Ok(Self {
            all_users: spec.get_bool("allUsers").unwrap_or(false),
            local_ops: spec.get_bool("localOps").unwrap_or(false),
            idle_connections: spec.get_bool("idleConnections").unwrap_or(false),
            idle_cursors: spec.get_bool("idleCursors").unwrap_or(false),
            truncate: spec.get_bool("truncateOps").unwrap_or(false),
        })
    }
}

pub(crate) struct Source {
    options: Options,
    registry: Arc<Registry>,
    engine: Weak<Engine>,
    rows: Option<VecDeque<Document>>,
}

impl Source {
    pub fn new(options: Options, registry: Arc<Registry>, engine: &Arc<Engine>) -> Self {
        Self {
            options,
            registry,
            engine: Arc::downgrade(engine),
            rows: None,
        }
    }

    pub fn next(&mut self) -> Result<Option<Document>> {
        if self.rows.is_none() {
            let mut rows = self
                .registry
                .visible(self.options.idle_connections, self.options.all_users)?;
            if let Some(engine) = self.engine.upgrade() {
                if self.options.all_users && crate::authorization::access::may_observe(None, true) {
                    rows.extend(engine.sampling_operations());
                }
                if self.options.idle_cursors {
                    rows.extend(engine.idle_cursors(self.registry.host(), self.options.all_users)?);
                }
                // Coordinator work belongs to the config shard. Check the
                // active caller again when a deferred snapshot runs at getMore.
                if self.options.all_users
                    && !self.options.local_ops
                    && crate::router::active()
                    && crate::authorization::access::may_observe(None, true)
                {
                    rows.extend(engine.resharding_operations()?);
                }
            }
            // Truncation is applied to the diagnostic copy, never the command
            // being executed or the cursor's retained originating command.
            if self.options.truncate {
                for row in &mut rows {
                    crate::operation::truncate(row)?;
                }
            }
            self.rows = Some(rows.into());
        }
        Ok(self.rows.as_mut().expect("operation snapshot").pop_front())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operation_stage_validation_matches_reference_replies() {
        fn unhex(value: &str) -> Vec<u8> {
            value
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect()
        }
        let directory = tempfile::tempdir().unwrap();
        let store = crate::storage::Store::open(directory.path()).unwrap();
        let engine = Engine::new(store);
        let mut context = crate::document::Context::new(engine).unwrap();
        let mut differences = Vec::new();
        for (index, line) in include_str!("../tests/fixtures/operation_stage.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let (request, expected) = line.split_once('\t').unwrap();
            let request = unhex(request);
            let command = crate::codec::decode(&request).unwrap();
            let actual = context.execute_with_raw(&command, Some(&request), false, 1);
            if crate::codec::encode(&actual).unwrap() != unhex(expected) {
                differences.push(format!(
                    "case {index}: {command:?}\nactual {actual:?}\nexpected {:?}",
                    crate::codec::decode(&unhex(expected)).unwrap()
                ));
            }
        }
        assert!(
            differences.is_empty(),
            "{} differences:\n{}",
            differences.len(),
            differences.join("\n")
        );
    }
}
