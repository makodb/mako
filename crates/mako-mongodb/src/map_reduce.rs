//! Lower mapReduce to a private aggregation. Keep the input, script scope,
//! spill files and any terminal write within the lifetime of this command.
use super::{command, out, Context, Cursor, CursorSource, Error, Hint, Instant, Result};
use crate::{
    administrative::Request,
    ddl_request::{missing, unknown, wrong_type, wrong_types},
};
use bson::{doc, Bson, Document};
use std::collections::HashSet;

#[path = "map_reduce/output.rs"]
mod output;
pub(crate) use output::{Mode, Output};

pub(crate) const HELP: &str =
    "Runs the mapReduce command. See http://dochub.mongodb.org/core/mapreduce for details.";

struct Options<'a> {
    map: &'a str,
    reduce: &'a str,
    finalize: Option<&'a str>,
    scope: Option<&'a Document>,
    sort: Option<&'a Document>,
    query: Option<&'a Document>,
    limit: Option<i64>,
    collation: Option<&'a Document>,
    bypass: bool,
    out: Output<'a>,
}

fn script<'a>(name: &str, v: &'a Bson) -> Result<&'a str> {
    match v {
        Bson::String(s) | Bson::JavaScriptCode(s) => Ok(s.as_str()),
        _ => Err(Error::bad_value(format!(
            "'{name}' must be of string or code type"
        ))),
    }
}

impl<'a> Options<'a> {
    fn parse(req: &'a Request<'_>, database: &'a str) -> Result<Self> {
        let mut map = None;
        let mut reduce = None;
        let mut finalize = None;
        let mut out = None;
        let mut scope = None;
        let mut query = None;
        let mut sort = None;
        let mut limit = None;
        let mut collation = None;
        let mut bypass = false;
        let mut seen = HashSet::new();
        for field in &req.fields.0[1..] {
            let Some(key) = field.name.as_str() else {
                return Err(unknown("mapReduce", &field.name));
            };
            if crate::request_metadata::FIELDS.contains(&key) {
                continue;
            }
            let v = field.value.as_ref();
            field.check_duplicate(&mut seen, "mapReduce")?;
            if field.is_null()
                && matches!(
                    key,
                    "finalize"
                        | "scope"
                        | "sort"
                        | "query"
                        | "limit"
                        | "collation"
                        | "bypassDocumentValidation"
                        | "verbose"
                        | "jsMode"
                )
            {
                continue;
            }
            match key {
                "map" => map = Some(script(key, v)?),
                "reduce" => reduce = Some(script(key, v)?),
                "out" => out = Some(Output::parse(v, database)?),
                "finalize" => finalize = Some(script(key, v)?),
                "scope" => {
                    scope = Some(
                        v.as_document()
                            .ok_or_else(|| Error::bad_value("'scope' must be an object"))?,
                    )
                }
                "sort" | "query" | "collation" => {
                    let obj = v
                        .as_document()
                        .ok_or_else(|| wrong_type(&format!("mapReduce.{key}"), v, "object"))?;
                    match key {
                        "sort" => sort = Some(obj),
                        "query" => query = Some(obj),
                        _ => collation = Some(obj),
                    }
                }
                "limit" => {
                    if crate::compare::rank(v) != 10 {
                        return Err(wrong_types(
                            "mapReduce.limit",
                            v,
                            "int, double, long, decimal",
                        ));
                    }
                    limit = Some(match v {
                        Bson::Double(d) => *d as i64,
                        _ => crate::key::numeric_truncated_integer(v)?.unwrap_or(0),
                    });
                }
                "bypassDocumentValidation" | "verbose" | "jsMode" => {
                    let b = v
                        .as_bool()
                        .ok_or_else(|| wrong_type(&format!("mapReduce.{key}"), v, "bool"))?;
                    if key == "bypassDocumentValidation" {
                        bypass = b;
                    }
                }
                _ => return Err(unknown("mapReduce", &field.name)),
            }
        }
        Ok(Self {
            map: map.ok_or_else(|| missing("mapReduce.map"))?,
            out: out.ok_or_else(|| missing("mapReduce.out"))?,
            reduce: reduce.ok_or_else(|| missing("mapReduce.reduce"))?,
            finalize,
            scope,
            sort,
            query,
            limit,
            collation,
            bypass,
        })
    }

    fn check(&self) -> Result<()> {
        if self.sort.is_some_and(Document::is_empty) {
            return Err(Error::new(
                15976,
                "Location15976",
                "The mapReduce sort option must have at least one sort key",
            ));
        }
        if self.limit.is_some_and(|n| n <= 0) {
            return Err(Error::new(
                15958,
                "Location15958",
                "The limit specified to mapReduce must be positive",
            ));
        }
        Ok(())
    }

    fn stages(&self) -> Result<Vec<Bson>> {
        let mut stages = Vec::new();
        if let Some(query) = self.query {
            stages.push(doc! {"$match":query.clone()}.into());
        }
        if let Some(sort) = self.sort {
            stages.push(doc! {"$sort":sort.clone()}.into());
        }
        if let Some(limit) = self.limit {
            stages.push(doc! {"$limit":limit}.into());
        }
        stages.push(doc!{"$project":{"_id":false,"emits":{"$_internalJsEmit":{"eval":self.map,"this":"$$ROOT"}}}}.into());
        stages.push(doc! {"$unwind":"$emits"}.into());
        stages.push(doc!{"$group":{"_id":"$emits.k","value":{"$_internalJsReduce":{"data":"$emits","eval":self.reduce}}}}.into());
        let finalize = self.finalize.map(|f| {
            Bson::Document(doc! {"$project":{"_id":true,"value":{"$function":{
                "body":f,"args":["$_id","$value"],"lang":"js"
            }}}})
        });
        stages.extend(finalize.clone());
        self.out
            .append(&mut stages, self.reduce, finalize.as_ref())?;
        Ok(stages)
    }
}

fn internal(mut error: Error) -> Error {
    if error.code == 166 && error.message == b"mapReduce on a view is not supported" {
        return error;
    }
    if let Some(message) = error
        .message
        .strip_prefix(b"PlanExecutor error during aggregation :: caused by :: ")
    {
        error.message = message.to_vec();
    }
    error.with_context("MapReduce internal error")
}

// The size limit applies to the results array, independently of the reply
// envelope. Retain only the first row for diagnostics once the array is too
// large. Keep counting the encoded bytes without materializing all groups.
fn inline(
    pipeline: &mut crate::aggregate::Pipeline,
    tx: &mut crate::storage::DocumentTransaction<'_>,
    db: &str,
    src: &str,
    generation: Option<[u8; 12]>,
) -> Result<Document> {
    use crate::{expression::MAX_RESULT_BYTES, expression_value::Value};
    let mut rows = Vec::new();
    let mut size = 5usize;
    let mut index = 0usize;
    loop {
        crate::session_cache::check_interrupt()?;
        let (batch, more) = pipeline.value_batch(tx, db, src, generation, 1024)?;
        for row in batch {
            size = size
                .saturating_add(index.to_string().len() + 2)
                .saturating_add(row.bytes());
            if size > 125 * 1024 * 1024 {
                return Err(Error::new(
                    13548,
                    "Location13548",
                    "mapReduce result exceeds the BSON buffer limit",
                ));
            }
            if size <= MAX_RESULT_BYTES || rows.is_empty() {
                rows.push(row);
            } else {
                rows.truncate(1);
            }
            index += 1;
        }
        if !more {
            break;
        }
    }
    if size > MAX_RESULT_BYTES {
        return Err(crate::wire_bson::oversized_shared(
            size,
            MAX_RESULT_BYTES,
            Some((b"0", &rows[0])),
        ));
    }
    let array = Value::array(rows);
    array.validate_planned_document()?;
    Ok(doc! {"results":array.materialize(MAX_RESULT_BYTES)?,"ok":1.0})
}

fn check_source(
    tx: &mut crate::storage::DocumentTransaction<'_>,
    db: &str,
    src: &str,
) -> Result<()> {
    if tx.view_definition(db, src)?.is_some() {
        return Err(Error::new(
            166,
            "CommandNotSupportedOnView",
            "mapReduce on a view is not supported",
        ));
    }
    Ok(())
}

fn prepare(
    pipeline: &mut crate::aggregate::Pipeline,
    tx: &mut crate::storage::DocumentTransaction<'_>,
    db: &str,
    src: &str,
) -> Result<Option<[u8; 12]>> {
    check_source(tx, db, src)?;
    let identity = tx.collection_scan_identity(db, src)?;
    pipeline.resolve_hint(tx, db, src, &Hint::None, identity.is_some())?;
    if let Some(index) = identity.and_then(|(_, id)| pipeline.index_for_stats(id)) {
        tx.index_access(db, index);
    }
    Ok(identity.map(|(generation, _)| generation))
}

fn translate(
    ctx: &mut Context,
    db: &str,
    opts: &Options<'_>,
) -> Result<(crate::aggregate::Pipeline, Option<Box<out::Target>>)> {
    if let Some(scope) = opts.scope {
        crate::javascript::set_globals(scope);
    }
    let stages = opts.stages()?;
    let context = ctx.engine.store.expression_context().with_database(db);
    let (output, values) = out::Target::split(&stages, db, opts.bypass, &context)?;
    // MapReduce uses an implicit _id key. Unlike a user-supplied aggregation
    // pipeline it checks a destination view only when publishing results.
    let pipeline = crate::aggregate::Pipeline::parse(values, &context, true, &Hint::None)?;
    Ok((pipeline, output))
}

pub(super) fn explain(
    ctx: &mut Context,
    mut command: Document,
    request: &crate::explain::Request,
) -> Result<Document> {
    // Concern and deadline checks belong to the outer explain command.
    // Keep the original BSON for the command field in the reply.
    for option in ["readConcern", "writeConcern", "maxTimeMS"] {
        command.remove(option);
    }
    let req = Request::stable(&command, None, "mapReduce")?;
    let (db, src) = req.collection()?;
    let options = Options::parse(&req, db)?;
    let default = ctx
        .engine
        .store
        .namespace_ordering(&mut ctx.worker, db, Some(src))?;
    let _ordering = default.resolve(options.collation)?.for_pipeline().enter();
    options.check()?;
    let (pipeline, output) = translate(ctx, db, &options).map_err(internal)?;
    // Retain only the stage description. Neither a destination cursor
    // nor a write transaction is created, including for executionStats.
    let terminal = output
        .as_deref()
        .map(out::Target::explain)
        .transpose()
        .map_err(internal)?;
    ctx.engine
        .store
        .read_transaction(&mut ctx.worker, |tx| {
            check_source(tx, db, src)?;
            pipeline.explain(tx, (db, src), &Hint::None, request, terminal)
        })
        .map_err(internal)
}

fn run(
    ctx: &mut Context,
    command: &Document,
    db: &str,
    src: &str,
    opts: &Options<'_>,
) -> Result<Document> {
    let (mut pipeline, output) = translate(ctx, db, opts)?;
    if output.is_none() {
        return ctx.engine.store.read_transaction(&mut ctx.worker, |tx| {
            let generation = prepare(&mut pipeline, tx, db, src)?;
            inline(&mut pipeline, tx, db, src, generation)
        });
    }
    let mut cursor = Cursor {
        collation: crate::collation::current(),
        diagnostic: crate::cursor_diagnostic::Diagnostic::new(command),
        database: db.into(),
        collection: src.into(),
        api: command::ApiParameters::from_validated(command),
        session: crate::session::Metadata::parse(command)?.id,
        generation: None,
        identifier: None,
        source: CursorSource::Aggregate {
            pipeline: Box::new(pipeline),
            collection: src.into(),
            output,
        },
        remaining: None,
        skip: 0,
        remaining_time: None,
        touched: Instant::now(),
    };
    ctx.aggregate_page(&mut cursor, usize::MAX, true, |cursor, tx| {
        let CursorSource::Aggregate { pipeline, .. } = &mut cursor.source else {
            unreachable!()
        };
        cursor.generation = prepare(pipeline, tx, db, src)?;
        Ok(())
    })?;
    Ok(opts.out.write_response())
}

pub(crate) fn execute(
    command: &Document,
    raw: Option<&[u8]>,
    sequences: bool,
    context: Option<&mut Context>,
) -> Result<Document> {
    let req = Request::parse(command, raw, "mapReduce", sequences)?;
    if req.help_requested()? {
        return Ok(doc! {"help":format!("help for: mapReduce {HELP}"),"ok":1.0});
    }
    let (db, src) = req.collection()?;
    let options = Options::parse(&req, db)?;
    crate::operation::set_deadline(
        req.check_options(false, !matches!(options.out, Output::Inline))?,
    );
    crate::session_cache::check_interrupt()?;
    let mut context = context;
    let default = match context.as_deref_mut() {
        Some(ctx) => ctx
            .engine
            .store
            .namespace_ordering(&mut ctx.worker, db, Some(src))?,
        None => Default::default(),
    };
    let _ordering = default.resolve(options.collation)?.for_pipeline().enter();
    options.check()?;
    let ctx = context.ok_or_else(|| Error::unsupported("mapReduce requires a document engine"))?;
    run(ctx, &req.metadata.command, db, src, &options).map_err(internal)
}
