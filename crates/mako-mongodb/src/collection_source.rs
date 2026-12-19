//! First-stage diagnostics that take their inputs from a collection rather
//! than its documents. Both resolve views at open and defer materialization
//! until the pipeline first requests a row.
use crate::{
    aggregate::Pipeline,
    catalog::Snapshot,
    command::bson_type_name,
    error::{Error, Result},
    expression::Context,
    storage::DocumentTransaction,
};
use bson::{Bson, Document};

#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Index,
    PlanCache,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Index => "$indexStats",
            Self::PlanCache => "$planCacheStats",
        }
    }

    pub fn placement(self) -> Error {
        Error::new(
            40602,
            "Location40602",
            format!(
                "{} is only valid as the first stage in a pipeline",
                self.name()
            ),
        )
    }

    pub fn validate(self, value: &Bson, strict: bool) -> Result<()> {
        if strict {
            return Err(Error::new(
                323,
                "APIStrictError",
                format!(
                    "{} is not allowed with 'apiStrict: true' in API Version 1",
                    self.name()
                ),
            ));
        }
        match self {
            Self::Index if !value.as_document().is_some_and(Document::is_empty) => Err(Error::new(
                28803,
                "Location28803",
                "The $indexStats stage specification must be an empty object",
            )),
            Self::Index => Ok(()),
            Self::PlanCache => plan_cache_options(value),
        }
    }

    pub fn open(
        self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<Snapshot> {
        match self {
            Self::Index => tx.index_stats(database, collection),
            Self::PlanCache => crate::plan_cache::stats::snapshot(tx, database, collection),
        }
    }
}

fn plan_cache_options(value: &Bson) -> Result<()> {
    let parse = |message: String| Error::new(9, "FailedToParse", message);
    let spec = value.as_document().ok_or_else(|| {
        parse(format!(
            "$planCacheStats value must be an object. Found: {}",
            bson_type_name(value)
        ))
    })?;
    let Some((name, flag)) = spec.iter().next() else {
        return Ok(());
    };
    if name != "allHosts" {
        return Err(parse(format!(
            "$planCacheStats parameters object may contain only 'allHosts' field. Found: {name}"
        )));
    }
    let all_hosts = flag.as_bool().ok_or_else(|| {
        Error::new(
            13111,
            "Location13111",
            format!(
                "wrong type for field (allHosts) {} != bool",
                bson_type_name(flag)
            ),
        )
    })?;
    if spec.len() > 1 {
        return Err(parse(
            "$planCacheStats parameters object may contain at most one field.".into(),
        ));
    }
    if all_hosts {
        return Err(Error::new(
            4503200,
            "Location4503200",
            "$planCacheStats stage supports allHosts parameter only for sharded clusters",
        ));
    }
    Ok(())
}

pub(crate) fn source<'a>(
    stages: &[Bson],
    collection: Option<&'a str>,
    context: &Context,
    allow_disk: bool,
) -> Result<Option<(Kind, &'a str, Pipeline)>> {
    let mut found = None;
    let mut misplaced = None;
    for (index, stage) in stages.iter().enumerate() {
        let (name, value) = stage.as_document().unwrap().iter().next().unwrap();
        let kind = match name.as_str() {
            Some("$indexStats") => Kind::Index,
            Some("$planCacheStats") => Kind::PlanCache,
            _ => continue,
        };
        kind.validate(value, context.api_strict())?;
        found.get_or_insert(kind);
        if index > 0 {
            misplaced.get_or_insert(kind);
        }
    }
    let Some(kind) = found else { return Ok(None) };
    let first = stages[0].as_document().unwrap().keys().next().unwrap();
    // Nested parse errors precede namespace validation. Position checks on
    // subsequent source stages happen after it.
    let tail = if misplaced.is_none() {
        match Pipeline::parse_external(&stages[1..], context, allow_disk) {
            Ok(pipeline) => Some(pipeline),
            Err(error) if collection.is_none() && error.code == 40602 => None,
            Err(error) => return Err(error),
        }
    } else {
        None
    };
    let Some(collection) = collection else {
        if first == "$documents" || first == crate::storage::catalog_stage::NAME {
            return Err(kind.placement());
        }
        return Err(Error::new(
            73,
            "InvalidNamespace",
            format!("{{aggregate: 1}} is not valid for '{first}'; a collection is required."),
        ));
    };
    if first == "$documents" {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            "'$documents' can only be run with {aggregate: 1}",
        ));
    }
    if let Some(misplaced) = misplaced {
        return Err(misplaced.placement());
    }
    Ok(Some((
        kind,
        collection,
        tail.expect("validated source pipeline"),
    )))
}
