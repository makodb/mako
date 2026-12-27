//! Validate the complete IDL envelope before preparing individual operations.
use super::*;
use crate::command::bson_type_name;

pub(super) struct Request<'a> {
    pub operations: Vec<Operation<'a>>,
    pub namespaces: Vec<(&'a str, &'a str)>,
    pub ordered: bool,
    pub errors_only: bool,
    pub acknowledged: bool,
    pub batch_size: usize,
    pub variables: Option<&'a Document>,
    pub bypass_timestamps: bool,
    pub bypass_validation: bool,
    pub strict: bool,
    pub deadline: Option<Instant>,
    pub help: bool,
}

pub(super) struct Operation<'a> {
    pub kind: &'a str,
    pub namespace: usize,
    pub document: &'a Document,
    pub multi: bool,
    pub upsert: bool,
}

fn absent(value: &Bson) -> bool {
    matches!(value, Bson::Null | Bson::Undefined)
}

fn wrong(path: &str, value: &Bson, expected: &str) -> Error {
    Error::new(
        14,
        "TypeMismatch",
        format!(
            "BSON field '{path}' is the wrong type '{}', expected type '{expected}'",
            bson_type_name(value)
        ),
    )
}

fn unknown(path: &str) -> Error {
    Error::new(
        40415,
        "IDLUnknownField",
        format!("BSON field '{path}' is an unknown field."),
    )
}

fn missing(path: &str) -> Error {
    Error::new(
        40414,
        "IDLFailedToParse",
        format!("BSON field '{path}' is missing but a required field"),
    )
}

fn object<'a>(path: &str, value: &'a Bson) -> Result<Option<&'a Document>> {
    if absent(value) {
        return Ok(None);
    }
    value
        .as_document()
        .map(Some)
        .ok_or_else(|| wrong(path, value, "object"))
}

fn flag(path: &str, value: &Bson, default: bool) -> Result<bool> {
    if absent(value) {
        return Ok(default);
    }
    value.as_bool().ok_or_else(|| wrong(path, value, "bool"))
}

fn number(
    path: &str,
    field: &(impl AsRef<[u8]> + std::fmt::Display + ?Sized),
    value: &Bson,
) -> Result<usize> {
    let count = crate::key::numeric_i64(value)?.ok_or_else(|| Error::new(14, "TypeMismatch", format!("BSON field '{path}' is the wrong type '{}', expected types '[double, decimal, long, int']", bson_type_name(value))))?;
    usize::try_from(count).map_err(|_| {
        Error::bad_value(format!(
            "BSON field '{field}' value must be >= 0, actual value '{count}'"
        ))
    })
}

impl<'a> Request<'a> {
    pub fn parse(command: &'a Document) -> Result<Self> {
        let help = crate::distinct::help_requested(command)?;
        let mut deadline = None;
        if let Some(value) = command.get("maxTimeMS") {
            let count = crate::key::numeric_i64(value)?
                .ok_or_else(|| Error::bad_value("maxTimeMS must be a number"))?;
            if !(0..=i64::from(i32::MAX)).contains(&count) {
                return Err(Error::bad_value(format!(
                    "{count} value for maxTimeMS is out of range [0, 2147483647]"
                )));
            }
            if crate::key::numeric_integer(value)? != Some(count) {
                return Err(Error::bad_value("maxTimeMS has non-integral value"));
            }
            if count != 0 {
                deadline = Some(Instant::now() + Duration::from_millis(count as u64));
            }
        }
        command::validate_generic_fields(command)?;
        let mut request = Self {
            operations: Vec::new(),
            namespaces: Vec::new(),
            ordered: true,
            errors_only: false,
            acknowledged: true,
            batch_size: usize::MAX,
            variables: None,
            bypass_timestamps: false,
            bypass_validation: false,
            strict: command.get_bool("apiStrict").unwrap_or(false),
            deadline,
            help,
        };
        let mut has_operations = false;
        let mut has_namespaces = false;
        for (field, value) in command {
            let path = format!("bulkWrite.{field}");
            match field.as_str() {
                Some("bulkWrite")
                | Some("$db")
                | Some("$readPreference")
                | Some("apiVersion")
                | Some("apiStrict")
                | Some("apiDeprecationErrors")
                | Some("comment")
                | Some("help")
                | Some("maxTimeMS") => (),
                Some("$clusterTime") if crate::replica::active() => (),
                field if field.is_some_and(|field| crate::session::FIELDS.contains(&field)) => (),
                Some("ops") | Some("nsInfo") => {
                    if absent(value) {
                        continue;
                    }
                    let entries = value
                        .as_array()
                        .ok_or_else(|| wrong(&path, value, "array"))?;
                    if field == "ops" {
                        has_operations = true;
                        for value in entries {
                            if let Some(document) = object(&path, value)? {
                                request
                                    .operations
                                    .push(Operation::parse(document, request.strict)?);
                            }
                        }
                    } else {
                        has_namespaces = true;
                        for value in entries {
                            if let Some(document) = object(&path, value)? {
                                let mut namespace = None;
                                for (field, value) in document {
                                    let path = format!("bulkWrite.nsInfo.{field}");
                                    match field.as_str() {
                                        Some("ns") if absent(value) => (),
                                        Some("ns") => namespace = Some(value.as_str().ok_or_else(|| wrong(&path, value, "string"))?),
                                        Some("collectionUUID") | Some("encryptionInformation") | Some("isTimeseriesNamespace") | Some("shardVersion") | Some("databaseVersion") => return Err(Error::unsupported(format!("bulkWrite namespace option {field} is not implemented"))),
                                        _ => return Err(unknown(&path)),
                                    }
                                }
                                let namespace =
                                    namespace.ok_or_else(|| missing("bulkWrite.nsInfo.ns"))?;
                                request
                                    .namespaces
                                    .push(namespace.split_once('.').unwrap_or((namespace, "")));
                            }
                        }
                    }
                }
                Some("ordered") => request.ordered = flag(&path, value, true)?,
                Some("errorsOnly") => request.errors_only = flag(&path, value, false)?,
                Some("bypassEmptyTsReplacement") => {
                    if request.strict {
                        return Err(Error::new(
                            323,
                            "APIStrictError",
                            "bypassEmptyTsReplacement is not in API Version 1",
                        ));
                    }
                    request.bypass_timestamps = flag(&path, value, false)?;
                }
                Some("bypassDocumentValidation") => {
                    if !absent(value)
                        && !matches!(
                            value,
                            Bson::Boolean(_)
                                | Bson::Int32(_)
                                | Bson::Int64(_)
                                | Bson::Double(_)
                                | Bson::Decimal128(_)
                        )
                    {
                        return Err(Error::new(14, "TypeMismatch", format!("BSON field '{path}' is the wrong type '{}', expected types '[long, double, decimal, int, bool']", bson_type_name(value))));
                    }
                    request.bypass_validation = crate::write_concern::safe_bool(
                        &path,
                        value,
                        "long, double, decimal, int, bool",
                    )?
                    .unwrap_or(false);
                }
                Some("let") => request.variables = object(&path, value)?,
                Some("cursor") => {
                    if let Some(options) = object(&path, value)? {
                        for (field, value) in options {
                            let path = format!("bulkWrite.cursor.{field}");
                            if field != "batchSize" {
                                return Err(unknown(&path));
                            }
                            if !absent(value) {
                                request.batch_size = number(&path, field, value)?;
                            }
                        }
                    }
                }
                Some("writeConcern") => (),
                Some("readConcern")
                    if crate::read_metadata::write_time_bound(command, "bulkWrite").is_some() => {}
                Some("readConcern") => {
                    if let Some(concern) = object("request.readConcern", value)? {
                        for (field, value) in concern {
                            if field != "level" {
                                return Err(Error::unsupported(format!(
                                    "readConcern.{field} is not implemented"
                                )));
                            }
                            if absent(value) {
                                continue;
                            }
                            let level = value
                                .as_str()
                                .ok_or_else(|| wrong("readConcern.level", value, "string"))?;
                            if level != "local" {
                                return Err(Error::new(72, "InvalidOptions", format!("Command bulkWrite does not support {{ readConcern: {{ level: \"{level}\", provenance: \"clientSupplied\" }} }} :: caused by :: read concern not supported")));
                            }
                        }
                    }
                }
                Some("stmtId")
                | Some("stmtIds")
                | Some("$_originalQuery")
                | Some("$_originalCollation") => {
                    return Err(Error::unsupported(format!(
                        "bulkWrite option {field} is not implemented"
                    )))
                }
                _ => return Err(unknown(&path)),
            }
        }
        if !has_namespaces {
            return Err(missing("bulkWrite.nsInfo"));
        }
        if !has_operations {
            return Err(missing("bulkWrite.ops"));
        }
        if request.operations.is_empty() || request.operations.len() > MAX_WRITE_BATCH_SIZE {
            return Err(Error::new(
                16,
                "InvalidLength",
                format!(
                    "Write batch sizes must be between 1 and 100000. Got {} operations.",
                    request.operations.len()
                ),
            ));
        }
        for (database, collection) in &request.namespaces {
            if database.is_empty()
                || collection.is_empty()
                || database.contains([' ', '/', '\\', '$', '\0'])
                || collection.starts_with('.')
                || collection.contains('\0')
            {
                let ns = if collection.is_empty() {
                    (*database).to_owned()
                } else {
                    format!("{database}.{collection}")
                };
                return Err(Error::new(
                    73,
                    "InvalidNamespace",
                    format!("Invalid namespace specified for bulkWrite: '{ns}'"),
                ));
            }
        }
        for operation in &request.operations {
            if operation.namespace >= request.namespaces.len() {
                let mut message = b"BulkWrite ops entry ".to_vec();
                crate::bson_diagnostic::document(&mut message, &operation.normalized())?;
                message.extend_from_slice(b" has an invalid nsInfo index.");
                return Err(Error::from_bytes(2, "BadValue", message));
            }
        }
        if !help && command.get_str("$db") != Ok("admin") {
            return Err(Error::new(
                13,
                "Unauthorized",
                "bulkWrite may only be run against the admin database.",
            ));
        }
        request.acknowledged = crate::write_concern::parse(command)?.acknowledged;
        Ok(request)
    }
}

impl<'a> Operation<'a> {
    fn parse(document: &'a Document, strict: bool) -> Result<Self> {
        let name = document.keys().next();
        let kind = name.and_then(bson::FieldName::as_str);
        let Some(kind @ ("insert" | "update" | "delete")) = kind else {
            return Err(crate::ddl_request::unknown(
                "bulkWrite",
                name.map(bson::FieldName::as_bytes).unwrap_or(b""),
            ));
        };
        let mut namespace = None;
        let mut multi = false;
        let mut upsert = false;
        for (field, value) in document {
            let path = format!("bulkWrite.ops.{field}");
            match field.as_str() {
                name if name == Some(kind) => {
                    if !absent(value) {
                        namespace = Some(number(&path, field, value)?);
                    }
                }
                Some("document") if kind == "insert" => {
                    object(&path, value)?;
                }
                Some("filter") | Some("collation") if kind != "insert" => {
                    object(&path, value)?;
                }
                Some("multi") if kind != "insert" => multi = flag(&path, value, false)?,
                Some("upsert") if kind == "update" => upsert = flag(&path, value, false)?,
                Some("sort") | Some("constants") if kind == "update" => {
                    object(&path, value)?;
                    if field == "sort" && strict {
                        return Err(Error::new(
                            323,
                            "APIStrictError",
                            "BSON field 'bulkWrite.ops.sort' is not allowed with apiStrict:true.",
                        ));
                    }
                }
                Some("hint") if kind != "insert" => {
                    Hint::parse(Some(value)).map_err(|_| {
                        Error::new(9, "FailedToParse", "Hint must be a string or an object")
                    })?;
                }
                Some("arrayFilters") if kind == "update" => {
                    if absent(value) {
                        continue;
                    }
                    let filters = value
                        .as_array()
                        .ok_or_else(|| wrong(&path, value, "array"))?;
                    for (index, value) in filters.iter().enumerate() {
                        object(&format!("{path}.{index}"), value)?;
                    }
                }
                Some("updateMods") if kind == "update" => match value {
                    Bson::Document(_) => (),
                    Bson::Array(stages) => {
                        for value in stages {
                            if !matches!(value, Bson::Document(_)) {
                                return Err(Error::new(
                                    14,
                                    "TypeMismatch",
                                    "Each element of the 'pipeline' array must be an object",
                                ));
                            }
                        }
                    }
                    _ => {
                        return Err(Error::new(
                            9,
                            "FailedToParse",
                            "Update argument must be either an object or an array",
                        ))
                    }
                },
                Some("upsertSupplied")
                | Some("sampleId")
                | Some("$_allowShardKeyUpdatesWithoutFullShardKeyInQuery")
                    if kind != "insert" =>
                {
                    return Err(Error::unsupported(format!(
                        "bulkWrite operation option {field} is not implemented"
                    )))
                }
                _ => return Err(unknown(&path)),
            }
        }
        let namespace = namespace.ok_or_else(|| missing(&format!("bulkWrite.ops.{kind}")))?;
        let field = if kind == "insert" {
            "document"
        } else {
            "filter"
        };
        if document.get(field).is_none_or(absent) {
            return Err(missing(&format!("bulkWrite.ops.{field}")));
        }
        if kind == "update" && !document.contains_key("updateMods") {
            return Err(missing("bulkWrite.ops.updateMods"));
        }
        Ok(Self {
            kind,
            namespace,
            document,
            multi,
            upsert,
        })
    }

    fn normalized(&self) -> Document {
        let mut value = Document::new();
        value.insert(self.kind, self.namespace as i32);
        if self.kind == "insert" {
            value.insert("document", self.document["document"].clone());
        } else {
            value.insert("filter", self.document["filter"].clone());
            if let Ok(sort) = self.document.get_document("sort") {
                value.insert("sort", sort.clone());
            }
            value.insert("multi", self.multi);
            if self.kind == "update" {
                value.insert("updateMods", self.document["updateMods"].clone());
                value.insert("upsert", self.upsert);
            }
            for name in ["arrayFilters", "hint", "constants", "collation"] {
                if let Some(field) = self.document.get(name).filter(|v| !absent(v)) {
                    value.insert(name, field.clone());
                }
            }
        }
        value
    }
}
