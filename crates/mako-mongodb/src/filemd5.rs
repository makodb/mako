//! Read GridFS chunks in file order from a single snapshot. The command
//! digest includes only the binary payload, independent of BSON framing.
use crate::{
    aggregate::Pipeline,
    command::bson_type_name,
    error::{Error, Result},
    expression::Context,
    hint::Hint,
    md5::Md5,
    query::{PlanContext, Query},
    read_metadata,
    storage::{DocumentTransaction, Store, Worker},
};
use bson::{doc, Bson, Document};
use std::time::Instant;

pub(crate) const HELP: &str = " example: { filemd5 : ObjectId(aaaaaaa) , root : \"fs\" }";

pub(crate) fn execute(
    store: &Store,
    worker: &mut Worker,
    command: &Document,
    raw: Option<&[u8]>,
) -> Result<Document> {
    if command.get_bool("apiStrict") == Ok(true) {
        return Err(Error::new(323, "APIStrictError", "Provided apiStrict:true, but the command filemd5 is not in API Version 1. Information on supported commands and migrations in API Version 1 can be found at https://dochub.mongodb.org/core/manual-versioned-api."));
    }
    let database = command
        .get_str("$db")
        .map_err(|_| Error::bad_value("invalid database name"))?;
    let root = match command.get("root") {
        Some(value) => value
            .as_str()
            .ok_or_else(|| Error::new(73, "InvalidNamespace", "'root' must be of type String"))?,
        None => "fs",
    };
    let collection = format!("{}.chunks", if root.is_empty() { "fs" } else { root });
    crate::collection_stats::validate_namespace(database, &collection)?;
    if crate::distinct::help_requested(command)? {
        return Ok(doc! {"help":format!("help for: filemd5 {HELP}"), "ok":1.0});
    }
    let deadline = read_metadata::deadline(command)?;
    read_metadata::local_concern(command, "filemd5", raw)?;
    if command.contains_key("writeConcern") {
        return Err(Error::new(
            72,
            "InvalidOptions",
            "Command does not support writeConcern",
        ));
    }
    if command.get_bool("partialOk") == Ok(true) {
        return Err(Error::unsupported(
            "filemd5 partial checksums for sharded files are not supported",
        ));
    }
    let file = command.get("filemd5").expect("dispatched command");
    store.read_transaction(worker, |tx| {
        checksum(tx, database, &collection, file, deadline)
    })
}

fn checksum(
    tx: &mut DocumentTransaction<'_>,
    database: &str,
    collection: &str,
    file: &Bson,
    deadline: Option<Instant>,
) -> Result<Document> {
    read_metadata::check_deadline(deadline)?;
    let mut digest = Md5::new();
    let mut count = 0i32;
    if let Some((generation, _)) = tx.collection_read_identity(database, collection)? {
        let filter = doc! {"files_id":{"$eq":file.clone()}, "n":{"$gte":0}};
        let sort = doc! {"files_id":1, "n":1};
        let hint = chunk_index(tx, database, collection, &filter, &sort)?;
        let stages = [
            Bson::Document(doc! {"$match":filter}),
            Bson::Document(doc! {"$sort":sort}),
        ];
        let mut pipeline = Pipeline::parse(&stages, &Context::default(), true, &hint)?;
        pipeline.resolve_hint(tx, database, collection, &hint, true)?;
        loop {
            read_metadata::check_deadline(deadline)?;
            let (rows, more) = pipeline.page(tx, database, collection, Some(generation), 32)?;
            for row in rows {
                read_metadata::check_deadline(deadline)?;
                let data = chunk(&row, count)
                    .map_err(|error| error.with_context("Executor error during filemd5 command"))?;
                digest.update(data);
                count = count
                    .checked_add(1)
                    .ok_or_else(|| Error::new(15, "Overflow", "too many GridFS chunks"))?;
            }
            if !more {
                break;
            }
        }
    }
    let hex = digest
        .finish()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    Ok(doc! {"numChunks":count, "md5":hex, "ok":1.0})
}

// MongoDB disallows collection scans for filemd5. Prefer the standard
// compound index. Other eligible leading fields may require a blocking sort.
fn chunk_index(
    tx: &mut DocumentTransaction<'_>,
    database: &str,
    collection: &str,
    filter: &Document,
    sort: &Document,
) -> Result<Hint> {
    let mut fallback = None;
    for index in tx.ordered_read_indexes(database, collection)? {
        let Ok(key) = index.spec.get_document("key") else {
            continue;
        };
        let mut fields = key.keys();
        let Some(first) = fields.next() else {
            continue;
        };
        if first != "files_id" && first != "n" {
            continue;
        }
        let hint = Hint::Index(index.spec.get("name").expect("catalog index name").clone());
        if first == "files_id" && fields.next().is_some_and(|next| next == "n") {
            return Ok(hint);
        }
        fallback = Some(hint);
    }
    if let Some(hint) = fallback {
        return Ok(hint);
    }
    let query = Query::parse(filter)?;
    let mut context = PlanContext::new(database, collection, &query);
    context.sort = Some(sort);
    Err(Error::new(
        291,
        "NoQueryExecutionPlans",
        "No indexed plans available, and running with 'notablescan' 2",
    )
    .with_context_bytes(&context.format()?))
}

fn chunk(row: &Document, expected: i32) -> Result<&[u8]> {
    let number = row
        .get("n")
        .map(crate::key::numeric_i32)
        .transpose()?
        .flatten();
    if number != Some(expected) {
        return Err(Error::new(10040, "Location10040", "chunks out of order"));
    }
    match row.get("data") {
        Some(Bson::Binary(data)) => Ok(&data.bytes),
        Some(value) => Err(Error::new(50849,"Location50849",format!("The element that calls binDataClean() must be type of BinData, but type of {} found.",bson_type_name(value)))),
        None => Err(Error::new(50848,"Location50848","The element that calls binDataClean() must be type of BinData, but type of misisng found. Field name is required")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Context, Engine};
    use std::sync::Arc;

    fn replay(store: Arc<Store>) {
        let mut context = Context::new(Engine::new(store)).unwrap();
        let mut differences = Vec::new();
        let cases = include_str!("../tests/fixtures/filemd5.hex");
        for (index, line) in cases.lines().enumerate() {
            let bytes = line
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect::<Vec<_>>();
            let case = crate::codec::decode(&bytes).unwrap();
            for command in case.get_array("setup").unwrap() {
                let reply = context.execute(command.as_document().unwrap(), 1);
                assert!(
                    reply.get_f64("ok") == Ok(1.0) && !reply.contains_key("writeErrors"),
                    "{reply:?}"
                );
            }
            let command = case.get_document("command").unwrap();
            let expected = case.get_document("expected").unwrap();
            let actual = context.execute(command, 1);
            if crate::codec::encode(&actual).unwrap() != crate::codec::encode(expected).unwrap() {
                differences.push(format!(
                    "{index} {command:?} got {actual:?} expected {expected:?}"
                ));
            }
        }
        assert_eq!(cases.lines().count(), 58);
        assert!(
            differences.is_empty(),
            "{} differences\n{}",
            differences.len(),
            differences.join("\n")
        );
    }

    #[test]
    fn filemd5_reference_in_memory() {
        replay(Store::in_memory().unwrap());
    }

    #[test]
    fn filemd5_reference_on_mako() {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap());
    }
}
