//! Standalone applyOps. Validate the batch shape before starting. Each
//! data operation then uses a separate transaction, including index and
//! validator maintenance. A later failure may leave earlier writes committed.
use super::{Context, Error, Query, Result};
use crate::server_admin::OplogEvent;
use crate::update::Update;
use crate::{
    administrative::Request,
    command::bson_type_name,
    ddl_request::{wrong_type, wrong_types},
};
use bson::{doc, Bson, Document};
use std::collections::HashSet;

#[path = "apply_ops/diff.rs"]
mod diff;
#[cfg(test)]
pub(crate) fn replay_delta(row: Document, delta: &Document) -> Result<Document> {
    diff::apply(row, delta)
}
#[path = "apply_ops/entry.rs"]
mod entry;
#[path = "apply_ops/write.rs"]
mod write;

pub(crate) const HELP: &str = "internal command to apply oplog entries\n{ applyOps : [ ] }";
const MAX_NESTING: usize = 10;

#[derive(Clone, Copy)]
struct Options {
    upsert: bool,
    bypass: bool,
    secondary: bool,
}

fn parse_error(req: &Request<'_>, error: Error) -> Error {
    let mut text = b"Failed to parse applyOps command: ".to_vec();
    text.extend_from_slice(b"{ ");
    for (i, f) in req.fields.0.iter().enumerate() {
        if i != 0 {
            text.extend_from_slice(b", ");
        }
        text.extend_from_slice(f.name.as_bytes());
        text.extend_from_slice(b": ");
        if let Err(e) = crate::bson_diagnostic::value(&mut text, &f.value) {
            return e;
        }
    }
    text.extend_from_slice(b" }");
    error.with_context_bytes(&text)
}

impl Options {
    fn parse(req: &Request<'_>) -> Result<Self> {
        let mut upsert = true;
        let mut secondary = false;
        let mut bypass = false;
        let mut seen = HashSet::new();
        let mut prepare = false;
        let mut partial = false;
        let mut count = false;
        for field in &req.fields.0[1..] {
            let Some(key) = field.name.as_str() else {
                continue;
            };
            let value = field.value.as_ref();
            if key == "oplogApplicationMode" {
                let mode = value.as_str().ok_or_else(|| {
                    let text = format!(
                        "\"oplogApplicationMode\" had the wrong type. Expected string, found {}",
                        bson_type_name(value)
                    );
                    Error::new(14, "TypeMismatch", text)
                        .with_context("Could not parse out oplogApplicationMode")
                })?;
                secondary = mode == "Secondary";
                if !matches!(
                    mode,
                    "ApplyOps" | "InitialSync" | "Secondary" | "Recovering"
                ) {
                    let text = format!("Invalid oplog application mode provided: {mode}");
                    return Err(Error::new(9, "FailedToParse", text)
                        .with_context("Could not parse oplogApplicationMode"));
                }
            }
            if key == "bypassDocumentValidation" {
                bypass = crate::operation_command::truthy(value)?;
            }
            field
                .check_duplicate(&mut seen, "applyOps")
                .map_err(|e| parse_error(req, e))?;
            if field.is_null() {
                continue;
            }
            if key == "applyOps" && !matches!(value, Bson::Array(_)) {
                return Err(parse_error(
                    req,
                    wrong_type("applyOps.applyOps", value, "array"),
                ));
            }
            if !matches!(
                key,
                "prepare" | "partialTxn" | "count" | "preCondition" | "alwaysUpsert"
            ) {
                continue;
            }
            let path = format!("applyOps.{key}");
            match key {
                "preCondition" => {
                    let err = if value.as_array().is_none() {
                        wrong_type(&path, value, "array")
                    } else {
                        Error::new(
                            6711600,
                            "Location6711600",
                            "applyOps command no longer supports the 'preCondition' option",
                        )
                    };
                    return Err(parse_error(req, err));
                }
                "count" => {
                    if !matches!(
                        value,
                        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
                    ) {
                        return Err(parse_error(
                            req,
                            wrong_types(&path, value, "int, double, long, decimal"),
                        ));
                    }
                    count = true;
                }
                _ => {
                    let flag = value
                        .as_bool()
                        .ok_or_else(|| parse_error(req, wrong_type(&path, value, "bool")))?;
                    match key {
                        "alwaysUpsert" => upsert = flag,
                        "prepare" => prepare = true,
                        _ => partial = true,
                    }
                }
            }
        }
        if prepare {
            return Err(Error::bad_value(
                "applyOps command can't have 'prepare' field",
            ));
        }
        if partial {
            return Err(Error::new(
                31056,
                "Location31056",
                "applyOps command can't have 'partialTxn' field.",
            ));
        }
        if count {
            return Err(Error::new(
                31240,
                "Location31240",
                "applyOps command can't have 'count' field.",
            ));
        }
        Ok(Self {
            upsert,
            bypass,
            secondary,
        })
    }
}

struct Batch<'a> {
    entries: Vec<entry::Entry<'a>>,
    options: Options,
}

impl<'a> Batch<'a> {
    fn parse(value: &'a Bson, options: Options, depth: usize) -> Result<Self> {
        if depth > MAX_NESTING {
            return Err(Error::new(9, "FailedToParse", "Too many nested applyOps"));
        }
        let list = value
            .as_array()
            .ok_or_else(|| entry::expected("applyOps", value, "array"))?;
        let mut entries = Vec::new();
        for (index, operation) in list.iter().enumerate() {
            crate::session_cache::check_interrupt()?;
            if let Some(item) = entry::Entry::parse(operation, index, depth, options)? {
                entries.push(item);
            }
        }
        Ok(Self { entries, options })
    }

    fn execute(&self, ctx: &mut Context, results: &mut Vec<bool>) -> Result<Option<Error>> {
        for operation in &self.entries {
            crate::session_cache::check_interrupt()?;
            operation.check_namespace()?;
            match operation.apply(ctx, self.options) {
                Ok(result) => results.push(result),
                Err(e) if e.code == 121 => results.push(false),
                Err(e) => {
                    results.push(false);
                    return Ok(Some(e));
                }
            }
        }
        Ok(None)
    }
}

fn response(results: Vec<bool>, error: Option<Error>) -> Document {
    let mut reply = doc! {"applied":results.len() as i32};
    let mut extra = Document::new();
    if let Some(error) = &error {
        reply.insert("code", error.code);
        reply.insert("codeName", error.name);
        reply.insert("errmsg", Bson::from_string_bytes(error.message.clone()));
        if error.code == 11000 {
            extra = error.response();
        }
    }
    let ok = !results.contains(&false);
    reply.insert("results", results);
    if error.is_none() && !ok {
        reply.extend(
            Error::new(
                8,
                "UnknownError",
                "applyOps had one or more errors applying ops",
            )
            .response(),
        );
    } else {
        reply.insert("ok", if error.is_none() { 1.0 } else { 0.0 });
        for key in ["keyPattern", "keyValue"] {
            if let Some(value) = extra.remove(key) {
                reply.insert(key, value);
            }
        }
    }
    reply
}

pub(crate) fn execute(
    command: &Document,
    raw: Option<&[u8]>,
    sequences: bool,
    context: Option<&mut Context>,
) -> Result<Document> {
    let req = Request::legacy(command, raw, "applyOps", sequences)?;
    if req.help_requested()? {
        return Ok(doc! {"help":format!("help for: applyOps {HELP}"),"ok":1.0});
    }
    crate::operation::set_deadline(req.check_options(false, true)?);
    let options = Options::parse(&req)?;
    let batch = Batch::parse(&req.fields.0[0].value, options, 0)?;
    let ctx = context.ok_or_else(|| Error::unsupported("applyOps requires a document engine"))?;
    let mut results = Vec::with_capacity(batch.entries.len());
    let error = batch.execute(ctx, &mut results)?;
    Ok(response(results, error))
}
