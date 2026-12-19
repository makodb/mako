//! The profile matcher sees selected top-level diagnostic fields. Reuse
//! catalog matching to retain BSON comparison and expression semantics.
use crate::{
    error::{Error, Result},
    expression::{Context, Dependencies},
    query::Query,
};
use bson::Document;
use std::collections::BTreeSet;

pub(super) struct Filter {
    pub(super) query: Query,
    pub(super) serialized: Document,
}

const FIELDS: &[&str] = &[
    "op",
    "ns",
    "command",
    "originatingCommand",
    "docsExamined",
    "keysExamined",
    "nreturned",
    "nMatched",
    "nModified",
    "nUpserted",
    "ninserted",
    "ndeleted",
    "keysInserted",
    "keysDeleted",
    "execStats",
    "allUsers",
    "user",
    "appName",
    "ts",
    "millis",
    "cpuNanos",
    "flowControl",
    "responseLength",
    "protocol",
    "storage",
    "locks",
    "numYield",
    "client",
    "planSummary",
    "cursorid",
    "cursorExhausted",
    "errCode",
    "errMsg",
    "errName",
    "replanned",
    "replanReason",
    "fromMultiPlanner",
    "fromPlanCache",
    "queryHash",
    "planCacheKey",
    "planCacheShapeHash",
    "hasSortStage",
    "usedDisk",
    "writeConflicts",
    "remoteOpWaitMillis",
    "writeConcern",
    "workingMillis",
    "durationMillis",
    "ok",
    "queryFramework",
    "prepareReadConflicts",
    "nBatches",
    "queryShapeHash",
    "planningTimeMicros",
];

impl Filter {
    pub(super) fn parse(value: &Document) -> Result<Self> {
        let mut query = Query::parse_catalog(value, &Context::default().for_query())?;
        let mut deps = Dependencies::default();
        query.dependencies(&mut deps);
        let unknown = deps
            .paths
            .iter()
            .map(|path| &path[0])
            .filter(|field| !field.as_str().is_some_and(|name| FIELDS.contains(&name)))
            .map(|field| field.to_string())
            .collect::<BTreeSet<_>>();
        if !unknown.is_empty() {
            return Err(Error::new(
                4910200,
                "Location4910200",
                format!(
                    "No such field (or fields) available for profile filter: {}",
                    unknown.into_iter().collect::<Vec<_>>().join(", ")
                ),
            ));
        }
        let serialized = query.serialize_matcher()?;
        Ok(Self { query, serialized })
    }
}
