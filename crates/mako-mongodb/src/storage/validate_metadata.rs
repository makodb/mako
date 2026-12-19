//! Check the requested Stable API against stored index and view definitions.
//! The version in apiParameters describes the check. It is independent of
//! the API options on the command itself.
use super::*;
use crate::{
    command::bson_type_name,
    ddl_request::{missing, unknown, wrong_type},
    read_metadata,
    request_fields::Fields,
    request_metadata,
};
use std::{collections::HashSet, time::Instant};

pub(crate) const HELP: &str = "validateDBMetadata checks that the stored metadata of a database/collection is valid within a particular API version. If 'db' parameter is specified, only runs validation against that database, if not the validation will be run againt all dbs. Similarly if 'collection' parameter is specified, the validation is only run against that collection, if not the validation is run against all collections.";
const NAME: &str = "validateDBMetadata";
const PARAMETERS: &str = "validateDBMetadata.apiParameters";

fn parameters(fields: &Fields<'_>) -> Result<bool> {
    let mut seen = HashSet::new();
    let mut version = None;
    let mut strict = false;
    for field in &fields.0 {
        match field.name.as_str() {
            Some("version") if field.is_null() => continue,
            Some("version") => {
                let value = field.value.as_string_bytes().ok_or_else(|| {
                    wrong_type(
                        "validateDBMetadata.apiParameters.version",
                        &field.value,
                        "string",
                    )
                })?;
                version = Some(value);
            }
            Some(name @ ("strict" | "deprecationErrors")) => {
                let flag = field.value.as_bool().ok_or_else(|| {
                    Error::new(
                        14,
                        "TypeMismatch",
                        format!(
                            "Field '{name}' should be a boolean value, but found: {}",
                            bson_type_name(&field.value)
                        ),
                    )
                })?;
                if name == "strict" {
                    strict = flag;
                }
            }
            _ => return Err(unknown(PARAMETERS, &field.name)),
        }
        field.check_duplicate(&mut seen, PARAMETERS)?;
    }
    let version = version.ok_or_else(|| missing("validateDBMetadata.apiParameters.version"))?;
    Ok(strict && version == b"1")
}

struct Request {
    database: Option<String>,
    collection: Option<String>,
    strict: bool,
    deadline: Option<Instant>,
}

impl Request {
    fn parse(fields: &Fields<'_>) -> Result<Self> {
        let (mut database, mut collection, mut strict) = (None, None, None);
        let mut seen = HashSet::new();
        for field in &fields.0 {
            match field.name.as_str() {
                Some("validateDBMetadata") => (),
                Some("apiParameters" | "db" | "collection") if field.is_null() => continue,
                Some("apiParameters") => strict = Some(parameters(&field.document(PARAMETERS)?)?),
                Some(name @ ("db" | "collection")) => {
                    let text = field.value.as_str().ok_or_else(|| {
                        wrong_type(&format!("{NAME}.{name}"), &field.value, "string")
                    })?;
                    if name == "db" {
                        database = Some(text.to_owned());
                    } else {
                        collection = Some(text.to_owned());
                    }
                }
                Some(key) if request_metadata::FIELDS.contains(&key) => continue,
                _ => return Err(unknown(NAME, &field.name)),
            }
            field.check_duplicate(&mut seen, NAME)?;
        }
        Ok(Self {
            database,
            collection,
            strict: strict.ok_or_else(|| missing(PARAMETERS))?,
            deadline: None,
        })
    }

    fn validate_name(&self, database: &str) -> Result<()> {
        let Some(name) = &self.collection else {
            return Ok(());
        };
        if name.is_empty() {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("Namespace {database} is not a valid collection name"),
            ));
        }
        if name.starts_with('.') {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("Collection names cannot start with '.': {name}"),
            ));
        }
        if name.contains('\0') {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                "namespaces cannot have embedded null characters",
            ));
        }
        Ok(())
    }
}

#[derive(Default)]
struct Report {
    entries: Vec<Document>,
    bytes: usize,
    truncated: bool,
}

impl Report {
    fn push(&mut self, database: &str, collection: &str, problem: Error) -> Result<()> {
        let entry = doc! {
            "ns": format!("{database}.{collection}"),
            "code":problem.code,
            "codeName":problem.name,
            "errmsg":Bson::from_string_bytes(problem.message),
        };
        self.bytes +=
            crate::codec::encode(&entry)?.len() + self.entries.len().to_string().len() + 2;
        if self.bytes + 64 > MAX_BSON_BYTES {
            self.truncated = true;
        } else {
            self.entries.push(entry);
        }
        Ok(())
    }

    fn response(self) -> Document {
        let mut result = doc! {"apiVersionErrors": self.entries};
        if self.truncated {
            result.insert("hasMoreErrors", true);
        }
        result.insert("ok", 1.0);
        result
    }
}

impl Store {
    pub(crate) fn validate_db_metadata(
        &self,
        worker: &mut Worker,
        command: &Document,
        raw: Option<&[u8]>,
    ) -> Result<Document> {
        if command.get_bool("apiStrict") == Ok(true) {
            return Err(Error::new(
                323,
                "APIStrictError",
                "Provided apiStrict:true, but the command validateDBMetadata is not in API Version 1. Information on supported commands and migrations in API Version 1 can be found at https://dochub.mongodb.org/core/manual-versioned-api.",
            ));
        }
        let fields = match raw {
            Some(raw) => Fields::raw(
                bson::RawDocument::from_bytes(raw)
                    .map_err(|error| Error::bad_value(error.to_string()))?,
            )?,
            None => Fields::borrowed(command),
        };
        let mut request = Request::parse(&fields)?;
        crate::session::validate(command)?;
        if crate::distinct::help_requested(command)? {
            return Ok(doc! {"help":format!("help for: {NAME} {HELP}"),"ok":1.0});
        }
        request.deadline = read_metadata::deadline(command)?;
        read_metadata::local_concern(command, NAME, raw)?;
        if command.contains_key("writeConcern") {
            return Err(Error::new(
                72,
                "InvalidOptions",
                "Command does not support writeConcern",
            ));
        }
        crate::operation::set_deadline(request.deadline);
        request_metadata::comment_size(command)?;
        let mut report = Report::default();
        self.read_transaction(worker, |tx| {
            if let Some(db) = &request.database {
                request_metadata::database_name(db.as_bytes())?;
                if db.is_empty() {
                    return Err(Error::new(
                        28539,
                        "Location28539",
                        "need a valid database name",
                    ));
                }
                if db.chars().any(|c| " /\\\"".contains(c)) {
                    return Err(Error::new(
                        13280,
                        "Location13280",
                        format!("invalid db name: {db}"),
                    ));
                }
                if !db.contains('$')
                    && (matches!(db.as_str(), "admin" | "local" | "config")
                        || tx.database_exists(db)?)
                {
                    request.validate_name(db)?;
                    tx.check_metadata(db, &request, &mut report)?;
                }
            } else {
                request.validate_name("admin")?;
                let mut start = vec![0];
                while let Some(db) = tx.next_catalog_database(&start)? {
                    read_metadata::check_deadline(request.deadline)?;
                    tx.check_metadata(&db, &request, &mut report)?;
                    if report.truncated {
                        break;
                    }
                    start = prefix_successor(&catalog_prefix(&db)?);
                }
            }
            read_metadata::check_deadline(request.deadline)
        })?;
        Ok(report.response())
    }
}

impl DocumentTransaction<'_> {
    fn check_metadata(&mut self, db: &str, request: &Request, report: &mut Report) -> Result<()> {
        // No supported catalog construct is deprecated in Stable API v1.
        if !request.strict {
            return Ok(());
        }
        let context = crate::expression::Context::with_cluster_time(self.clock.current())
            .with_database(db)
            .with_api_strict(true);
        let mut check_collection = |name: &str, collection: Collection| {
            read_metadata::check_deadline(request.deadline)?;
            if report.truncated {
                return Ok(());
            }
            if let Ok(predicate) = collection.options.get_document("validator") {
                if let Err(error) =
                    crate::collection_validator::Validator::parse(predicate, &context)
                {
                    if !matches!(error.code, 323 | 324) {
                        return Err(error);
                    }
                    report.push(db, name, error)?;
                }
            }
            for index in &collection.indexes {
                if index.build.is_some() || !crate::index_spec::excluded_by_strict_api(&index.spec)
                {
                    continue;
                }
                let index_name = index.spec.get_str("name").expect("validated index name");
                report.push(
                    db,
                    name,
                    Error::new(
                        323,
                        "APIStrictError",
                        format!(
                            "The index with name {index_name} is not allowed in API version 1."
                        ),
                    ),
                )?;
                if report.truncated {
                    break;
                }
            }
            Ok(())
        };
        if let Some(name) = &request.collection {
            if let Some(view) = self.view_definition(db, name)? {
                return crate::aggregate::Pipeline::validate_view(&view.pipeline, &context);
            }
            if let Some(collection) = self.lookup_collection(db, name)? {
                check_collection(name, collection)?;
            }
            return Ok(());
        }
        self.visit_collections(db, |_, name, collection| check_collection(name, collection))?;
        if !report.truncated {
            for view in self.view_definitions(db)?.values() {
                read_metadata::check_deadline(request.deadline)?;
                crate::aggregate::Pipeline::validate_view(&view.pipeline, &context)?;
            }
        }
        Ok(())
    }
}
