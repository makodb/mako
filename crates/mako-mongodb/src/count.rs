//! The count command keeps cardinality outside plan trials. Exact single-range
//! index counts compare encoded keys and do not reconstruct BSON key values.
use crate::{
    command::{validate_field_name, validate_generic_fields},
    error::{Error, Result},
    hint::{Hint, ScanOrder},
    index_bounds::Bounds,
    index_catalog::Target,
    query::Query,
    storage::{DocumentTransaction, Scan},
};
use bson::{spec::BinarySubtype, Bson, Document, Uuid};

pub(crate) fn target(command: &Document) -> Result<Target> {
    validate_generic_fields(command)?;
    match command.get("count") {
        Some(Bson::String(name) | Bson::Symbol(name))
            if !name.is_empty() && !name.starts_with('.') && !name.contains(['\0', '$']) =>
        {
            Ok(Target::Name(name.clone()))
        }
        Some(Bson::Binary(value)) if value.subtype == BinarySubtype::Uuid => {
            let bytes = value.bytes.as_slice().try_into().map_err(|_| {
                Error::new(207, "InvalidUUID", "collection UUID must contain 16 bytes")
            })?;
            Ok(Target::Uuid(Uuid::from_bytes(bytes)))
        }
        _ => Err(Error::new(
            73,
            "InvalidNamespace",
            "invalid count namespace",
        )),
    }
}

pub(crate) struct Request<'a> {
    collation: Option<&'a Document>,
    query: Query,
    hint: Hint,
    skip: u64,
    limit: Option<u64>,
    api_strict: bool,
}

fn object<'a>(value: &'a Bson, field: &str) -> Result<Option<&'a Document>> {
    match value {
        Bson::Null | Bson::Undefined => Ok(None),
        Bson::Document(value) => Ok(Some(value)),
        _ => Err(Error::new(
            14,
            "TypeMismatch",
            format!("{field} must be an object"),
        )),
    }
}

impl<'a> Request<'a> {
    pub fn parse(command: &'a Document, context: &crate::expression::Context) -> Result<Self> {
        let mut query = Document::new();
        let mut skip = 0;
        let mut limit = None;
        let mut hint = Hint::None;
        for (field, value) in command {
            validate_field_name(
                field,
                &[
                    "count",
                    "query",
                    "limit",
                    "skip",
                    "hint",
                    "fields",
                    "collation",
                    "readConcern",
                    "maxTimeMS",
                    "$queryOptions",
                    "mirrored",
                    "sampleId",
                    "encryptionInformation",
                    "writeConcern",
                    "help",
                ],
            )?;
            match field.as_str() {
                "query" => query = object(value, field)?.cloned().unwrap_or_default(),
                "limit" => {
                    if !matches!(
                        value,
                        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
                    ) {
                        return Err(Error::bad_value("limit must be numeric"));
                    }
                    let value = crate::key::numeric_integer(value)?.ok_or_else(|| {
                        Error::new(
                            9,
                            "FailedToParse",
                            "limit must be an exact signed 64-bit integer",
                        )
                    })?;
                    let value = value
                        .checked_abs()
                        .ok_or_else(|| Error::bad_value("limit magnitude is too large"))?
                        as u64;
                    limit = (value != 0).then_some(value);
                }
                "skip" => {
                    if matches!(value, Bson::Null | Bson::Undefined) {
                        continue;
                    }
                    let value = crate::key::numeric_i64(value)?
                        .ok_or_else(|| Error::new(14, "TypeMismatch", "skip must be numeric"))?;
                    if value < 0 {
                        return Err(Error::bad_value("skip must be nonnegative"));
                    }
                    skip = value as u64;
                }
                "hint" => hint = Hint::parse(Some(value))?,
                "collation" => {
                    if let Some(spec) = object(value, field)?.filter(|spec| !spec.is_empty()) {
                        crate::collation::binary(spec)?;
                    }
                }
                "$queryOptions" => {
                    object(value, field)?;
                }
                "readConcern" => {
                    if let Some(concern) = object(value, field)? {
                        read_concern(concern)?;
                    }
                }
                "mirrored" if !matches!(value, Bson::Boolean(_)) => {
                    return Err(Error::new(14, "TypeMismatch", "mirrored must be boolean"));
                }
                "maxTimeMS" => {
                    let count = crate::key::numeric_i64(value)?
                        .ok_or_else(|| Error::bad_value("maxTimeMS must be numeric"))?;
                    if !(0..=i64::from(i32::MAX)).contains(&count)
                        || matches!(value, Bson::Double(number) if !number.is_finite() || number.fract() != 0.0)
                    {
                        return Err(Error::bad_value("invalid maxTimeMS"));
                    }
                    if count != 0 {
                        return Err(Error::unsupported("command deadlines are not implemented"));
                    }
                }
                "writeConcern" => {
                    return Err(Error::new(
                        72,
                        "InvalidOptions",
                        "count does not support writeConcern",
                    ))
                }
                "sampleId" | "encryptionInformation" => {
                    return Err(Error::unsupported(format!("{field} is not implemented")))
                }
                _ => (),
            }
        }
        hint.natural_direction()?;
        let mut query = Query::parse_with_context(&query, context, false)?;
        if query.uses_expression() && !hint.secondary() {
            let bounded =
                hint.natural_direction()?.is_none() && query.identifier_bounds()?.is_some();
            query.prepare_expression_constants(bounded);
        }
        Ok(Self {
            collation: command
                .get_document("collation")
                .ok()
                .filter(|spec| !spec.is_empty()),
            query,
            hint,
            skip,
            limit,
            api_strict: command.get_bool("apiStrict").unwrap_or(false),
        })
    }

    pub fn execute(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: Option<&str>,
    ) -> Result<u64> {
        let Some(collection) = collection else {
            return Ok(0);
        };
        if self.query.match_all() && !self.hint.explicit() {
            let count = (tx.identifier_record_count(database, collection)? as u64)
                .saturating_sub(self.skip);
            return Ok(self.limit.map_or(count, |limit| count.min(limit)));
        }
        let mut counter = Counter {
            skip: self.skip,
            limit: self.limit,
            count: 0,
        };
        if self.hint.secondary() {
            let Hint::Index(value) = &self.hint else {
                unreachable!()
            };
            let Some(index) = tx
                .resolve_secondary_hint(database, collection, value, self.api_strict)
                .map_err(|error| {
                    error.with_plan_context(|| {
                        crate::query::PlanContext {
                            collation: self.collation,
                            ..crate::query::PlanContext::new(database, collection, &self.query)
                        }
                        .format()
                    })
                })?
            else {
                return Ok(0);
            };
            let mut query = self.query.clone();
            query.prepare_secondary_expression_constants(&index)?;
            let plan = crate::secondary_bounds::Plan::new(&index, &query)?;
            let exact = query.count_secondary_exact(&plan, &index)?;
            if exact && plan.step_single() {
                return tx.count_index_bounds(
                    database,
                    collection,
                    Some(&index),
                    &plan.scan,
                    self.skip,
                    self.limit,
                );
            }
            let dedup = index
                .paths
                .as_ref()
                .is_none_or(|paths| paths.iter().any(|path| !path.is_empty()));
            if let Some(plans) = query.count_secondary_trials(&index)? {
                let plans = plans
                    .into_iter()
                    .map(|(plan, prefix, filter)| (plan, prefix, false, filter))
                    .collect();
                let mut trial = crate::secondary_trial::Executor::with_output(
                    plans,
                    dedup,
                    output(),
                    Vec::new(),
                );
                trial.prepare(tx, &index, database, collection, 0, None)?;
                while trial.next(tx, &index)?.is_some() {
                    if !counter.accept() {
                        break;
                    }
                }
            } else {
                let mut scan = crate::secondary_step::Scan::new(plan, false, dedup, 0);
                let mut slots = crate::merge_slots::Slots::new(1);
                loop {
                    match scan.work(tx, &index, &mut slots)? {
                        crate::index_scan::Step::Advanced((key, record)) => {
                            let matched = if exact {
                                true
                            } else {
                                match tx.fetch_secondary_reference(&index, &key, &record)? {
                                    Some(document) => query.matches(&document)?,
                                    None => false,
                                }
                            };
                            if matched && !counter.accept() {
                                break;
                            }
                        }
                        crate::index_scan::Step::NeedTime => (),
                        crate::index_scan::Step::Eof => break,
                    }
                }
            }
            return Ok(counter.count);
        }
        self.hint.validate_collection(true).map_err(|error| {
            error.with_plan_context(|| {
                crate::query::PlanContext {
                    collation: self.collation,
                    ..crate::query::PlanContext::new(database, collection, &self.query)
                }
                .format()
            })
        })?;
        let natural = self.hint.natural_direction()?;
        let bounds = if natural.is_none() {
            self.query.identifier_bounds()?
        } else {
            None
        };
        if natural.is_none()
            && (self.hint.index() || bounds.is_some())
            && self.query.count_identifier_exact()
        {
            let bounds = bounds.clone().unwrap_or_else(Bounds::all);
            if bounds.intervals.len() <= 1 {
                return tx.count_index_bounds(
                    database, collection, None, &bounds, self.skip, self.limit,
                );
            }
        }
        if natural.is_none() {
            if let Some(plans) = self.query.count_identifier_trials()? {
                let mut trial =
                    crate::plan_trial::Executor::with_output(plans, None, output(), Vec::new());
                trial.prepare(tx, database, collection)?;
                while trial.next(tx, database, collection)?.is_some() {
                    if !counter.accept() {
                        break;
                    }
                }
                return Ok(counter.count);
            }
        }
        let mut branches = if natural.is_none() {
            self.query.identifier_branches()?.map(|plans| {
                crate::index_branches::Cursor::new(plans, crate::index_branches::Order::Sequential)
            })
        } else {
            None
        };
        if branches.is_none() && (self.hint.index() || bounds.is_some()) {
            let mut scan = crate::index_scan::Scan::new(bounds.unwrap_or_else(Bounds::all));
            loop {
                match scan.work(tx, database, collection, false)? {
                    crate::index_scan::Step::Advanced((_, record)) => {
                        if let Some(document) = tx.fetch_reference(&record)? {
                            if self.query.matches(&document)? && !counter.accept() {
                                break;
                            }
                        }
                    }
                    crate::index_scan::Step::NeedTime => (),
                    crate::index_scan::Step::Eof => break,
                }
            }
            return Ok(counter.count);
        }
        let order = if self.hint.index() || bounds.is_some() {
            ScanOrder::Identifier(false)
        } else {
            ScanOrder::Natural(natural.unwrap_or(false))
        };
        tx.visit_documents_after(
            database,
            collection,
            None,
            Scan {
                order,
                bounds: bounds.as_ref(),
                branches: branches.as_mut(),
            },
            |_, document| Ok(!self.query.matches(&document)? || counter.accept()),
        )?;
        Ok(counter.count)
    }
}

fn output() -> crate::plan_trial::Output {
    crate::plan_trial::Output::Pipeline {
        transform: None,
        projection: None,
        empty: true,
        materialized: false,
    }
}

struct Counter {
    skip: u64,
    limit: Option<u64>,
    count: u64,
}
impl Counter {
    fn accept(&mut self) -> bool {
        if self.skip != 0 {
            self.skip -= 1;
        } else {
            self.count += 1;
        }
        self.limit != Some(self.count)
    }
}

fn read_concern(concern: &Document) -> Result<()> {
    for (field, value) in concern {
        match field.as_str() {
            "level" => match value {
                Bson::Null | Bson::Undefined => (),
                Bson::String(value)
                    if matches!(value.as_str(), "local" | "available" | "majority") => {}
                Bson::String(value) if value == "snapshot" => {
                    return Err(Error::new(
                        72,
                        "InvalidOptions",
                        "count does not support snapshot reads",
                    ))
                }
                Bson::String(value) if value == "linearizable" => {
                    return Err(Error::new(
                        123,
                        "NotAReplicaSet",
                        "linearizable reads require a replica set",
                    ))
                }
                Bson::String(_) => return Err(Error::bad_value("unknown readConcern level")),
                _ => {
                    return Err(Error::new(
                        14,
                        "TypeMismatch",
                        "readConcern.level must be a string",
                    ))
                }
            },
            "afterClusterTime" | "atClusterTime" | "afterOpTime" => {
                return Err(Error::unsupported("causal readConcern is not implemented"))
            }
            _ => {
                return Err(Error::new(
                    40415,
                    "IDLUnknownField",
                    "unknown readConcern field",
                ))
            }
        }
    }
    Ok(())
}
