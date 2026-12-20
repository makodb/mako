//! Ordinary write commands finish IDL parsing before extracting write concern.
use super::*;
use write_statement::Statement;

pub(super) struct Request<'a> {
    pub database: &'a str,
    pub collection: &'a str,
    pub statements: Vec<Statement<'a>>,
    pub documents: Vec<&'a Document>,
    pub variables: Option<&'a Document>,
    pub ordered: bool,
    pub strict: bool,
    pub bypass_timestamps: bool,
    pub bypass_validation: bool,
    pub acknowledged: bool,
}

impl<'a> Request<'a> {
    pub fn write(&self, statement: &Statement<'a>) -> crate::find_modify::Write<'a> {
        let fields = statement.document;
        crate::find_modify::Write {
            database: self.database,
            collection: self.collection,
            query: fields.get_document("q").expect("validated write predicate"),
            update: fields.get("u"),
            array_filters: fields.get_array("arrayFilters").ok().map(Vec::as_slice),
            sort: fields.get_document("sort").ok(),
            hint: fields.get("hint"),
            variables: self.variables,
            constants: fields.get_document("c").ok(),
            collation: fields.get_document("collation").ok(),
            multi: statement.multi,
            upsert: statement.upsert,
            strict: self.strict,
            bypass_timestamps: self.bypass_timestamps,
            bypass_validation: self.bypass_validation,
            deadline: None,
        }
    }

    pub fn parse(command: &'a Document, kind: &str) -> Result<Self> {
        command::validate_generic_fields(command)?;
        let batch = match kind {
            "insert" => "documents",
            "update" => "updates",
            "delete" => "deletes",
            _ => unreachable!("ordinary write command"),
        };
        let mut request = Self {
            database: string(command, "$db")?,
            collection: string(command, kind)?,
            statements: Vec::new(),
            documents: Vec::new(),
            variables: None,
            ordered: true,
            strict: command.get_bool("apiStrict").unwrap_or(false),
            bypass_timestamps: false,
            bypass_validation: false,
            acknowledged: true,
        };
        let mut supplied = false;
        let mut unsupported = None;
        for (field, value) in command {
            let path = format!("{kind}.{field}");
            match field.as_str() {
                field if field == Some(batch) => {
                    if matches!(value, Bson::Null | Bson::Undefined) {
                        continue;
                    }
                    let entries = value
                        .as_array()
                        .ok_or_else(|| write_statement::wrong(&path, value, "array"))?;
                    supplied = true;
                    for (index, entry) in entries.iter().enumerate() {
                        if let Some(document) =
                            write_statement::object(&format!("{path}.{index}"), Some(entry))?
                        {
                            if kind == "insert" {
                                request.documents.push(document);
                            } else {
                                request.statements.push(Statement::parse(
                                    document,
                                    kind == "update",
                                    request.strict,
                                )?);
                            }
                        }
                    }
                }
                Some("let") if kind != "insert" => {
                    request.variables = write_statement::object(&path, Some(value))?;
                }
                Some("ordered") => {
                    if !matches!(value, Bson::Null | Bson::Undefined) {
                        request.ordered = value
                            .as_bool()
                            .ok_or_else(|| write_statement::wrong(&path, value, "bool"))?;
                    }
                }
                Some("bypassDocumentValidation") => {
                    request.bypass_validation = crate::write_concern::safe_bool(
                        &path,
                        value,
                        "bool, long, double, int, decimal",
                    )?
                    .unwrap_or(false);
                }
                Some("bypassEmptyTsReplacement") => {
                    if request.strict {
                        return Err(Error::new(
                            323,
                            "APIStrictError",
                            format!("BSON field '{path}' is not allowed with apiStrict:true."),
                        ));
                    }
                    request.bypass_timestamps = value.as_bool().ok_or_else(|| Error::new(14, "TypeMismatch", format!(
                        "Field 'bypassEmptyTsReplacement' should be a boolean value, but found: {}", command::bson_type_name(value)
                    )))?;
                }
                Some("writeConcern" | "maxTimeMS") => (),
                Some("readConcern")
                    if crate::read_metadata::write_time_bound(command, kind).is_some() => {}
                // These are recognized generic request fields. Their pending
                // implementations must not mask an invalid transaction.
                Some("readConcern") | Some("help") => {
                    unsupported.get_or_insert_with(|| {
                        Error::new(
                            40415,
                            "IDLUnknownField",
                            format!("BSON field '{path}' is an unknown field."),
                        )
                    });
                }
                field
                    if field.is_some_and(|field| {
                        command::validate_field_name(field, &[kind]).is_ok()
                    }) => {}
                _ => {
                    return Err(Error::new(
                        40415,
                        "IDLUnknownField",
                        format!("BSON field '{path}' is an unknown field."),
                    ))
                }
            }
        }
        if !supplied {
            return Err(Error::new(
                40414,
                "IDLFailedToParse",
                format!("BSON field '{kind}.{batch}' is missing but a required field"),
            ));
        }
        crate::session::validate(command)?;
        crate::operation::set_deadline(crate::read_metadata::deadline(command)?);
        if let Some(error) = unsupported {
            return Err(error);
        }
        let count = request.statements.len() + request.documents.len();
        if count == 0 || count > MAX_WRITE_BATCH_SIZE {
            return Err(Error::new(16, "InvalidLength", format!(
                "Write batch sizes must be between 1 and {MAX_WRITE_BATCH_SIZE}. Got {count} operations."
            )));
        }
        crate::authorization::access::check_write(
            kind,
            request.database,
            request.collection,
            kind,
            request.statements.iter().any(|s| s.upsert),
            request.bypass_validation,
        )?;
        request.acknowledged = crate::write_concern::parse(command)?.acknowledged;
        Ok(request)
    }
}
