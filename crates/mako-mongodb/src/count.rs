//! The count command keeps cardinality outside plan trials. Exact single-range
//! index counts compare encoded keys and do not reconstruct BSON key values.
use crate::{
    command::validate_database_field,
    error::{Error, Result},
    hint::{Hint, ScanOrder},
    index_bounds::Bounds,
    index_catalog::Target,
    query::Query,
    storage::{DocumentTransaction, Scan},
};
use bson::{spec::BinarySubtype, Bson, Document, Uuid};

mod explain;
#[path = "count_view.rs"]
mod view;
pub(crate) use explain::explain_target;

pub(crate) fn target(command: &Document) -> Result<Target> {
    validate_database_field(command)?;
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
    ordering: crate::collation::Collation,
    collation: Option<&'a Document>,
    query: Query,
    hint: Hint,
    skip: u64,
    limit: Option<u64>,
    api_strict: bool,
}

fn object<'a>(
    value: &'a Bson,
    field: &(impl AsRef<[u8]> + std::fmt::Display + ?Sized),
) -> Result<Option<&'a Document>> {
    match value {
        Bson::Null | Bson::Undefined => Ok(None),
        Bson::Document(value) => Ok(Some(value)),
        _ => Err(crate::ddl_request::wrong_type(
            &format!("count.{field}"),
            value,
            "object",
        )),
    }
}

impl<'a> Request<'a> {
    pub(crate) fn distributed(
        store: &crate::storage::Store,
        worker: &mut crate::storage::Worker,
        namespace: (&str, &str),
        command: &'a Document,
        context: &crate::expression::Context,
    ) -> Result<Option<Document>> {
        let empty = Document::new();
        let filter = command.get_document("query").unwrap_or(&empty);
        let gathered = crate::router::peer::gather(
            store,
            worker,
            namespace,
            filter,
            false,
            || {
                let request = Self::parse(command, context)?;
                if request.hint.explicit() || request.query.text().is_some() {
                    return Err(Error::unsupported(
                        "Distributed counts require an ordinary predicate",
                    ));
                }
                Ok((request, [0_u64; 2]))
            },
            |(request, counts), doc, remote| {
                let _scope = request.ordering.enter();
                if request.query.matches(&doc)? {
                    counts[usize::from(remote)] += 1;
                }
                Ok(())
            },
        )?;
        let Some(rows) = gathered else {
            return Ok(None);
        };
        let (request, counts) = rows.output;
        let limit = request.limit.unwrap_or(i64::MAX as u64);
        let cap = request.skip.saturating_add(limit).min(i64::MAX as u64);
        let local = counts[0].min(cap);
        let remote = counts[1].min(cap);
        let mut shards = Document::new();
        if rows.target != Some(true) {
            shards.insert("config", crate::capped::number(local as i64));
        }
        if rows.target != Some(false) {
            shards.insert(rows.owner, crate::capped::number(remote as i64));
        }
        let n = (local + remote).saturating_sub(request.skip).min(limit);
        Ok(Some(
            bson::doc! {"shards":shards,"n":crate::capped::number(n as i64),"ok":1.0},
        ))
    }

    /// A shard counts up to skip + limit. Only the router consumes skip.
    pub(crate) fn route(&mut self) -> u64 {
        if !crate::router::active() {
            return 0;
        }
        let skip = std::mem::take(&mut self.skip);
        self.limit = self
            .limit
            .map(|n| n.saturating_add(skip).min(i64::MAX as u64));
        skip
    }

    pub fn parse(command: &'a Document, context: &crate::expression::Context) -> Result<Self> {
        let default = crate::collation::current();
        let mut ordering = default.resolve(None)?;
        let mut query = Document::new();
        let mut skip = 0;
        let mut limit = None;
        let mut hint = Hint::None;
        for (field, value) in command {
            crate::ddl_request::field(
                "count",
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
                Some("query") => {
                    // Only the shard compiles the filter. An untargeted
                    // count still validates its envelope on the router.
                    let filter = object(value, field)?;
                    if !command
                        .get_str("$db")
                        .is_ok_and(crate::router::unregistered)
                    {
                        query = filter.cloned().unwrap_or_default();
                    }
                }
                Some("limit") => {
                    if !matches!(
                        value,
                        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
                    ) {
                        return Err(Error::bad_value(if crate::router::active() {
                            "limit value is not a valid number"
                        } else {
                            "limit must be numeric"
                        }));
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
                Some("skip") => {
                    if matches!(value, Bson::Null | Bson::Undefined) {
                        continue;
                    }
                    let value = crate::key::numeric_i64(value)?
                        .ok_or_else(|| Error::new(14, "TypeMismatch", "skip must be numeric"))?;
                    if value < 0 {
                        if crate::router::active() {
                            return Err(Error::bad_value(format!(
                                "BSON field 'skip' value must be >= 0, actual value '{value}'"
                            )));
                        }
                        return Err(Error::bad_value("skip must be nonnegative"));
                    }
                    skip = value as u64;
                }
                Some("hint") => hint = Hint::parse(Some(value))?,
                Some("collation") => {
                    if let Some(spec) = object(value, field)?.filter(|spec| !spec.is_empty()) {
                        ordering = default.resolve(Some(spec))?;
                    }
                }
                Some("$queryOptions") => {
                    object(value, field)?;
                }
                Some("mirrored") if !matches!(value, Bson::Boolean(_)) => {
                    return Err(Error::new(14, "TypeMismatch", "mirrored must be boolean"));
                }
                Some("maxTimeMS") => {
                    let _ = crate::read_metadata::deadline(command)?;
                }
                Some("writeConcern") => {
                    return Err(Error::new(
                        72,
                        "InvalidOptions",
                        "count does not support writeConcern",
                    ))
                }
                Some("sampleId") | Some("encryptionInformation") => {
                    return Err(Error::unsupported(format!("{field} is not implemented")))
                }
                _ => (),
            }
        }
        hint.natural_direction()?;
        let _collation = ordering.enter();
        let mut query = Query::parse_with_context(&query, context, false)?;
        if query.uses_expression() && !hint.secondary() {
            let bounded =
                hint.natural_direction()?.is_none() && query.identifier_bounds()?.is_some();
            query.prepare_expression_constants(bounded);
        }
        Ok(Self {
            ordering,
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

    fn indexes(
        &self,
        tx: &mut DocumentTransaction<'_>,
        (db, collection): (&str, &str),
        policy: &crate::plan_cache::filters::Policy,
        hint: &Hint,
    ) -> Result<Vec<crate::secondary_scan::Index>> {
        if hint.secondary() {
            let Hint::Index(value) = hint else {
                unreachable!()
            };
            Ok(tx
                .resolve_query_hint(db, collection, value, self.api_strict, &self.query)?
                .into_iter()
                .collect())
        } else if !hint.explicit() {
            tx.bounded_read_indexes(
                db,
                collection,
                &self.query,
                self.api_strict,
                policy,
                usize::MAX,
            )
        } else {
            Ok(Vec::new())
        }
    }

    pub fn execute(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: Option<&str>,
    ) -> Result<u64> {
        let _collation = self.ordering.enter();
        let Some(collection) = collection else {
            if self.query.text().is_some() && self.hint.explicit() {
                return Err(Error::bad_value("text and hint not allowed in same query"));
            }
            return Ok(0);
        };
        let policy = tx.index_filter(
            database,
            collection,
            &self.query,
            None,
            Vec::new,
            &self.hint,
        )?;
        let hint = policy.hint(&self.hint);
        if self.query.match_all() && !hint.explicit() {
            let count = (tx.identifier_record_count(database, collection)? as u64)
                .saturating_sub(self.skip);
            return Ok(self.limit.map_or(count, |limit| count.min(limit)));
        }
        let mut counter = Counter {
            skip: self.skip,
            limit: self.limit,
            count: 0,
        };
        if self.query.text().is_some() {
            let mut query = self.query.clone();
            let options = crate::text_search::Options {
                strict: self.api_strict,
                hinted: hint.explicit(),
                ..Default::default()
            };
            let (index, mut scan) = tx
                .text_index(database, collection, &mut query, &policy, options)
                .map_err(|error| {
                    error.with_plan_context(|attempted| {
                        crate::query::PlanContext {
                            collation: self.collation,
                            ..crate::query::PlanContext::new(database, collection, &query)
                        }
                        .format_count(tx, attempted)
                    })
                })?;
            tx.index_access(database, index.id);
            while let Some((_, document)) = scan.next(tx, database, collection, &index)? {
                if query.matches(&document)? && !counter.accept() {
                    break;
                }
            }
            return Ok(counter.count);
        }
        if self.query.near().is_some() {
            let Some(index) = tx
                .proximity_index(
                    database,
                    collection,
                    &self.query,
                    hint,
                    self.api_strict,
                    &policy,
                )
                .map_err(|error| {
                    error.with_plan_context(|attempted| {
                        crate::query::PlanContext {
                            collation: self.collation,
                            ..crate::query::PlanContext::new(database, collection, &self.query)
                        }
                        .format_count(tx, attempted)
                    })
                })?
            else {
                return Ok(0);
            };
            tx.index_access(database, index.id);
            crate::geo::near::visit(tx, &index, &self.query, |_| Ok(counter.accept()))?;
            return Ok(counter.count);
        }
        let mut indexes = self
            .indexes(tx, (database, collection), &policy, hint)
            .map_err(|error| {
                error.with_plan_context(|attempted| {
                    crate::query::PlanContext {
                        collation: self.collation,
                        ..crate::query::PlanContext::new(database, collection, &self.query)
                    }
                    .format_count(tx, attempted)
                })
            })?;
        if indexes.len() > 1 {
            let mut trial = crate::secondary_trial::Executor::read_choices(
                &self.query,
                &indexes,
                &(0..indexes.len()).collect::<Vec<_>>(),
                output(),
            )?;
            trial.prepare_across(tx, &indexes, database, collection)?;
            trial.register_access(tx, database, &indexes);
            while trial.next_across(tx, &indexes)?.is_some() {
                if !counter.accept() {
                    break;
                }
            }
            return Ok(counter.count);
        }
        let index = indexes.pop();
        if let Some(index) = index {
            let mut query = self.query.clone();
            query.prepare_secondary_expression_constants(&index)?;
            let plan = crate::secondary_bounds::Plan::new(&index, &query)?;
            if !query.trivially_false() {
                tx.index_access(database, index.id);
            }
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
            let dedup = index.dedup();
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
        if hint.secondary() {
            return Ok(0);
        }
        hint.validate_collection(true).map_err(|error| {
            error.with_plan_context(|attempted| {
                crate::query::PlanContext {
                    collation: self.collation,
                    ..crate::query::PlanContext::new(database, collection, &self.query)
                }
                .format_count(tx, attempted)
            })
        })?;
        let bound = tx.clustered_predicate(database, collection, &self.query)?;
        let query = bound.as_ref().unwrap_or(&self.query);
        let natural = if policy.identifier() {
            hint.natural_direction()?
        } else {
            Some(false)
        };
        let bounds = if natural.is_none() {
            query.identifier_bounds()?
        } else {
            None
        };
        if natural.is_none() && !query.trivially_false() && (hint.index() || bounds.is_some()) {
            tx.identifier_access(database, collection)?;
        }
        if natural.is_none() && (hint.index() || bounds.is_some()) && query.count_identifier_exact()
        {
            let bounds = bounds.clone().unwrap_or_else(Bounds::all);
            if bounds.intervals.len() <= 1 {
                return tx.count_index_bounds(
                    database, collection, None, &bounds, self.skip, self.limit,
                );
            }
        }
        if natural.is_none() {
            if let Some(plans) = query.count_identifier_trials()? {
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
            query.identifier_branches()?.map(|plans| {
                crate::index_branches::Cursor::new(plans, crate::index_branches::Order::Sequential)
            })
        } else {
            None
        };
        if branches.is_none() && (hint.index() || bounds.is_some()) {
            let mut scan = crate::index_scan::Scan::new(bounds.unwrap_or_else(Bounds::all));
            loop {
                match scan.work(tx, database, collection, false)? {
                    crate::index_scan::Step::Advanced((_, record)) => {
                        if let Some(document) = tx.fetch_reference(&record)? {
                            if query.matches(&document)? && !counter.accept() {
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
        let order = if hint.index() || bounds.is_some() {
            ScanOrder::Identifier(false)
        } else {
            ScanOrder::Natural(natural.unwrap_or(false))
        };
        if branches.is_none() && matches!(order, ScanOrder::Natural(_)) && !query.trivially_false()
        {
            tx.natural_access(database, collection)?;
        }
        tx.visit_documents_after(
            database,
            collection,
            None,
            Scan {
                order,
                bounds: bounds.as_ref(),
                branches: branches.as_mut(),
            },
            |_, document| Ok(!query.matches(&document)? || counter.accept()),
        )?;
        Ok(counter.count)
    }
}

fn output() -> crate::plan_trial::Output {
    crate::plan_trial::Output::raw(true)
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
