//! Validation and catalog normalization for secondary indexes.
//! Index construction and key maintenance are separate from this representation.
use crate::error::{Error, Result};
use crate::geo::index as geo;
use crate::text_search::catalog as text;
use crate::wildcard;
use bson::{doc, Bson, Document};
use std::cmp::Ordering;
mod clustered;
pub(crate) mod identifier;
mod ordering;

fn cannot_create(message: impl Into<String>) -> Error {
    Error::new(67, "CannotCreateIndex", message)
}

pub(crate) fn excluded_by_strict_api(spec: &Document) -> bool {
    spec.get_bool("sparse").unwrap_or(false) || text::is_text(spec)
}

pub(crate) fn hashed(spec: &Document) -> bool {
    spec.get_document("key")
        .is_ok_and(|key| key.values().any(|kind| kind.as_str() == Some("hashed")))
}

pub(crate) fn hashed_unique() -> Error {
    Error::new(
        16764,
        "Location16764",
        "Currently hashed indexes cannot guarantee uniqueness. Use a regular index.",
    )
}

fn wrong_type(field: &(impl AsRef<[u8]> + std::fmt::Display + ?Sized), kind: &str) -> Error {
    Error::new(14, "TypeMismatch", format!("index {field} must be {kind}"))
}

fn numeric(value: &Bson) -> bool {
    matches!(
        value,
        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
    )
}

fn number_double(value: &Bson) -> f64 {
    match value {
        Bson::Int32(value) => f64::from(*value),
        Bson::Int64(value) => *value as f64,
        Bson::Double(value) => *value,
        Bson::Decimal128(value) => value.to_string().parse::<f64>().unwrap_or(f64::NAN),
        _ => unreachable!(),
    }
}

fn flag(value: &Bson, field: &(impl AsRef<[u8]> + std::fmt::Display + ?Sized)) -> Result<bool> {
    match value {
        Bson::Boolean(value) => Ok(*value),
        value if numeric(value) => {
            Ok(crate::compare::compare(value, &Bson::Int32(0))? != Ordering::Equal)
        }
        _ => Err(wrong_type(field, "boolean or numeric")),
    }
}

pub(crate) fn expiration(value: &Bson) -> Result<i32> {
    if !numeric(value) {
        return Err(cannot_create(format!(
            "TTL index 'expireAfterSeconds' option must be numeric, but received a type of '{}",
            crate::command::bson_type_name(value)
        )));
    }
    if number_double(value).is_nan() {
        return Err(cannot_create(
            "TTL index 'expireAfterSeconds' option must not be NaN",
        ));
    }
    let seconds = crate::key::numeric_i64(value)?.expect("numeric expiration");
    let seconds = i32::try_from(seconds).map_err(|_| {
        cannot_create("TTL index 'expireAfterSeconds' must be within the range of a 32-bit integer")
    })?;
    if seconds < 0 {
        return Err(cannot_create(
            "TTL index 'expireAfterSeconds' option cannot be less than 0",
        ));
    }
    Ok(seconds)
}

fn key_pattern(pattern: &Document, identifier: bool) -> Result<()> {
    if pattern.is_empty() || crate::codec::encode(pattern)?.len() > 2048 {
        if identifier {
            return Err(cannot_create(if pattern.is_empty() {
                "Index keys cannot be empty."
            } else {
                "Index key pattern too large."
            }));
        }
        return Err(cannot_create(
            "index key pattern is empty or exceeds 2048 bytes",
        ));
    }
    let wildcard = pattern
        .iter()
        .any(|(name, value)| wildcard::field(name) && value.as_str().is_none());
    if wildcard && pattern.values().any(|value| value.as_str().is_some()) {
        return Err(cannot_create(
            "Can't use more than one index plugin for a single index.",
        ));
    }
    let plugin = pattern
        .values()
        .filter_map(Bson::as_str)
        .find(|kind| {
            matches!(
                *kind,
                "hashed" | "2dsphere" | "2dsphere_bucket" | "2d" | "text"
            )
        })
        .or(wildcard.then_some("wildcard"));
    if plugin == Some("text") {
        if let Some(unknown) = pattern.values().filter_map(Bson::as_str).find(|p| {
            !matches!(
                *p,
                "text" | "hashed" | "2dsphere" | "2dsphere_bucket" | "2d"
            )
        }) {
            return Err(cannot_create(format!("Unknown index plugin '{unknown}'")));
        }
    }
    if plugin.is_some_and(|first| {
        pattern
            .values()
            .filter_map(Bson::as_str)
            .any(|kind| kind != first)
    }) {
        return Err(cannot_create(
            "Can't use more than one index plugin for a single index.",
        ));
    }
    for (name, direction) in pattern {
        if let Bson::String(plugin) = direction {
            if !matches!(
                plugin.as_str(),
                "hashed" | "2d" | "2dsphere" | "2dsphere_bucket" | "text"
            ) {
                if identifier || wildcard::field(name) && plugin != "columnstore" {
                    return Err(cannot_create(format!("Unknown index plugin '{plugin}'")));
                }
                return Err(if plugin == "columnstore" {
                    Error::unsupported(format!("{plugin} indexes are not implemented"))
                } else {
                    cannot_create(format!("unknown index plugin {plugin}"))
                });
            }
        }
        if direction.as_str().is_none() {
            if !numeric(direction) {
                return Err(cannot_create(if identifier || plugin.is_some() {
                    format!("Values in v:2 index key pattern cannot be of type {}. Only numbers > 0, numbers < 0, and strings are allowed.", crate::command::bson_type_name(direction))
                } else {
                    "index direction must be nonzero numeric".to_owned()
                }));
            }
            // The reference validates directions through BSON numberDouble(),
            // including underflowing Decimal128 values and signed zero.
            let as_double = number_double(direction);
            if as_double.is_nan() || as_double == 0.0 {
                return Err(cannot_create(if identifier && as_double.is_nan() {
                    "Values in the index key pattern cannot be NaN."
                } else if (identifier || plugin.is_some()) && as_double == 0.0 {
                    "Values in the index key pattern cannot be 0."
                } else {
                    "index direction cannot be zero or NaN"
                }));
            }
        }
        if name == "_fts" && direction.as_str() != Some("text") {
            return Err(cannot_create(
                "Index key contains an illegal field name: '_fts'",
            ));
        }
        if name == "$**" && direction.as_str() == Some("text") {
            continue;
        }
        if name.contains('\0') {
            return Err(cannot_create("invalid index field name"));
        }
        let mut parts = name.split('.').enumerate().peekable();
        while let Some((offset, part)) = parts.next() {
            if wildcard && part == "$**" && parts.peek().is_none() {
                continue;
            }
            if part.is_empty() {
                if plugin == Some("text") || wildcard {
                    return Err(cannot_create("Index keys cannot contain an empty field."));
                }
                return Err(cannot_create("Index keys cannot be an empty field."));
            }
            if part.starts_with('$')
                && !(offset != 0 && matches!(part.as_str(), Some("$db" | "$id" | "$ref")))
            {
                return Err(cannot_create(
                    "Index key contains an illegal field name: field name starts with '$'.",
                ));
            }
        }
    }

    Ok(())
}

fn finish_plugin(output: Document) -> Result<Document> {
    validate_plugin(&output)?;
    Ok(output)
}

pub(crate) fn validate_plugin(spec: &Document) -> Result<()> {
    geo::Kind::parse(spec)?;
    let pattern = spec.get_document("key").expect("normalized index");
    let hashed = pattern
        .values()
        .filter(|kind| kind.as_str() == Some("hashed"))
        .count();
    if hashed != 0 && spec.get_bool("unique").unwrap_or(false) {
        return Err(hashed_unique());
    }
    if hashed > 1 {
        let mut message = format!(
            "A maximum of one index field is allowed to be hashed but found {hashed} for 'key' "
        )
        .into_bytes();
        crate::bson_diagnostic::document(&mut message, pattern)?;
        return Err(Error::from_bytes(31303, "Location31303", message));
    }
    Ok(())
}

pub(crate) fn information(spec: &Document) -> Document {
    let mut output = Document::new();
    for field in ["v", "unique", "hidden", "prepareUnique"] {
        if let Some(value) = spec.get(field) {
            output.insert(field, value.clone());
        }
    }
    output.extend(
        spec.iter()
            .filter(|(field, _)| {
                !matches!(
                    field.as_str(),
                    Some("v" | "unique" | "hidden" | "prepareUnique")
                )
            })
            .map(|(field, value)| (field.clone(), value.clone())),
    );
    output
}

fn attach_original(spec: &mut Document, original: Document) {
    spec.insert("originalSpec", original);
    if let Some(flag) = spec.remove("prepareUnique") {
        spec.insert("prepareUnique", flag);
    }
}

pub(crate) fn normalize(input: &Document) -> Result<Document> {
    // Only the time-series translator attaches an original specification.
    // Preserve it byte-for-byte alongside the physical descriptor when
    // reloading a catalog or serializing a first batch.
    if let Some(original) = input.get("originalSpec") {
        let mut physical = input.clone();
        physical.remove("originalSpec");
        let mut spec = normalize(&physical)?;
        let Some(original) = original.as_document() else {
            return Err(cannot_create("invalid original index specification"));
        };
        if original.get_str("name") != spec.get_str("name") || original.get_document("key").is_err()
        {
            return Err(cannot_create("invalid original index specification"));
        }
        attach_original(&mut spec, original.clone());
        return Ok(spec);
    }
    if input.contains_key("clustered") {
        return Err(cannot_create("A secondary index cannot be clustered"));
    }
    let normalized = ordering::resolve(input, normalize_base(input)?, None)?;
    wildcard::options(input, &normalized)?;
    finish_plugin(text::catalog(
        input,
        geo::catalog(
            input,
            finish_partial(input, finish_ttl(input, normalized, true)?)?,
        )?,
    )?)
}

/// Envelope and specification syntax are checked before resolving the target.
/// Catalog-level validation then follows the existing or missing collection path.
pub(crate) struct CommandSpec {
    original: Document,
    normalized: Document,
}

impl CommandSpec {
    pub(crate) fn bucket(physical: Document, logical: Option<&Document>) -> Result<Self> {
        let mut context = physical.clone();
        if let Some(logical) = logical {
            context.insert("originalSpec", logical.clone());
        }
        let wrap = |e| specification_context(&context, e);
        validate_fields(&context).map_err(wrap)?;
        if let Ok(key) = physical.get_document("key") {
            key_pattern(key, true).map_err(wrap)?;
        }
        match physical.get("name") {
            None => {
                return Err(wrap(Error::new(
                    9,
                    "FailedToParse",
                    "The 'name' field is a required property of an index specification",
                )))
            }
            Some(Bson::String(_)) => {}
            Some(value) => {
                return Err(wrap(Error::new(
                    14,
                    "TypeMismatch",
                    format!(
                        "The field 'name' must be a string, but got {}",
                        crate::command::bson_type_name(value)
                    ),
                )))
            }
        }
        let normalized = normalize_base_in(&physical, &context).map_err(|error| {
            if error.code == 67 {
                wrap(error)
            } else {
                error
            }
        })?;
        Ok(Self {
            original: context,
            normalized,
        })
    }
    /// getMore exposes the stored descriptor. Ordinary options keep the
    /// order supplied at creation after the fixed catalog fields.
    pub(crate) fn information(&self, spec: &Document) -> Document {
        if spec.contains_key("originalSpec")
            && spec.contains_key(geo::VERSION)
            && !self.original.contains_key(geo::VERSION)
        {
            let mut output = information(spec);
            let version = output.remove(geo::VERSION).unwrap();
            output.insert(geo::VERSION, version);
            return output;
        }
        if geo::geographic(spec) || text::is_text(spec) {
            return information(spec);
        }
        let mut output = Document::new();
        for field in ["v", "unique", "hidden", "prepareUnique", "key", "name"] {
            if let Some(value) = spec.get(field) {
                output.insert(field, value.clone());
            }
        }
        for field in self.original.keys() {
            if field != "collation" && !output.contains_key(field) {
                if let Some(value) = spec.get(field) {
                    output.insert(field, value.clone());
                }
            }
        }
        if let Some(locale) = spec.get("collation") {
            output.insert("collation", locale.clone());
        }
        output
    }

    pub fn parse(input: &Document) -> Result<Self> {
        let normalized = normalize_base(input).map_err(|error| {
            if error.code == 67 {
                specification_context(input, error)
            } else {
                error
            }
        })?;
        Ok(Self {
            original: input.clone(),
            normalized,
        })
    }

    pub fn finish_catalog(
        &self,
        collection_exists: bool,
        default: Option<&Document>,
    ) -> Result<Document> {
        let normalized = ordering::resolve(&self.original, self.normalized.clone(), default)?;
        if collection_exists {
            wildcard::options(&self.original, &normalized)?;
        }
        let output = if collection_exists {
            finish_ttl(
                &self.original,
                finish_partial(&self.original, normalized)?,
                false,
            )
        } else {
            finish_partial(
                &self.original,
                finish_ttl(&self.original, normalized, false)?,
            )
        }?;
        if !collection_exists {
            wildcard::options(&self.original, &output)?;
        }
        let mut spec = text::catalog(&self.original, geo::catalog(&self.original, output)?)?;
        if let Ok(logical) = self.original.get_document("originalSpec") {
            let mut original = logical.clone();
            original.remove("collation");
            for key in ["expireAfterSeconds", "v", "collation"] {
                if let Some(value) = spec.get(key) {
                    original.insert(key, value.clone());
                }
            }
            attach_original(&mut spec, original);
        }
        Ok(spec)
    }

    #[cfg(test)]
    pub fn finish(&self, collection_exists: bool) -> Result<Document> {
        finish_plugin(self.finish_catalog(collection_exists, None)?)
    }
}

#[cfg(test)]
pub(crate) fn normalize_command(input: &Document) -> Result<Document> {
    CommandSpec::parse(input)?.finish(false)
}

pub(crate) fn specification_context(spec: &Document, error: Error) -> Error {
    let mut context = b"Error in specification ".to_vec();
    match crate::bson_diagnostic::document(&mut context, spec) {
        Ok(()) => error.with_context_bytes(&context),
        Err(error) => error,
    }
}

fn finish_partial(input: &Document, output: Document) -> Result<Document> {
    if let Ok(filter) = output.get_document("partialFilterExpression") {
        let _ordering = crate::collation::Collation::for_index(&output)?.enter();
        let check = if output.get_bool("sparse").unwrap_or(false) {
            Err(cannot_create(
                "cannot mix \"partialFilterExpression\" and \"sparse\" options",
            ))
        } else {
            crate::query::Query::parse_partial(filter)?.validate_partial()
        };
        check.map_err(|error| {
            let mut spec = input.clone();
            // Catalog checks see the normalized TTL duration even when the
            // original value will later fail TTL validation. Keep that later
            // validation bound to the original definition.
            if let Some(value) = input.get("expireAfterSeconds") {
                spec.insert("expireAfterSeconds", expiration(value).unwrap_or(i32::MAX));
            }
            // Binary collation is removed before catalog-level filter checks.
            spec.remove("collation");
            if let Ok(original) = spec.get_document_mut("originalSpec") {
                original.insert("v", output.get("v").unwrap().clone());
            }
            if !spec.contains_key("v") {
                spec.insert("v", output.get("v").unwrap().clone());
            }
            if let Ok(locale) = output.get_document("collation") {
                spec.insert("collation", locale);
            }
            specification_context(&spec, error)
        })?;
    }
    Ok(output)
}

fn finish_ttl(input: &Document, mut output: Document, stored: bool) -> Result<Document> {
    if let Some(value) = input.get("expireAfterSeconds") {
        let seconds = expiration(value).map_err(|error| {
            let mut message = b". Index spec: ".to_vec();
            // The original definition is the diagnostic, including numeric type
            // and field order, before its duration is normalized for the catalog.
            match crate::bson_diagnostic::document(&mut message, input) {
                Ok(()) => {
                    message.extend_from_slice(b" :: caused by :: ");
                    message.extend_from_slice(&error.message);
                    Error::from_bytes(67, "CannotCreateIndex", message)
                }
                Err(error) => error,
            }
        })?;
        // A single text field expands to two physical columns in the catalog.
        // Command syntax is checked against the original, unexpanded key.
        let key = output.get_document("key").unwrap();
        if key.len() != 1 && !(stored && key.len() == 2 && key.get_str("_fts") == Ok("text")) {
            let mut message = b"TTL indexes are single-field indexes, compound indexes do not support TTL. Index spec: ".to_vec();
            crate::bson_diagnostic::document(&mut message, input)?;
            return Err(Error::from_bytes(67, "CannotCreateIndex", message));
        }
        output.insert("expireAfterSeconds", seconds);
    }
    if let Some(locale) = output.remove("collation") {
        output.insert("collation", locale);
    }
    if let Some(prepared) = output.remove("prepareUnique") {
        output.insert("prepareUnique", prepared);
    }
    Ok(output)
}

fn identifier_fields(input: &Document, version: i32) -> Result<()> {
    for field in input.keys() {
        if !field
            .as_str()
            .is_some_and(|field| ["key", "name", "v", "ns", "_id", "collation"].contains(&field))
        {
            let mut spec = input.clone();
            if field == "expireAfterSeconds" {
                spec.insert(
                    field,
                    expiration(input.get(field).unwrap()).unwrap_or(i32::MAX),
                );
            }
            if !spec.contains_key("v") {
                spec.insert("v", version);
            }
            let mut message = format!(
                "The field '{field}' is not valid for an _id index specification. Specification: "
            )
            .into_bytes();
            crate::bson_diagnostic::document(&mut message, &spec)?;
            return Err(Error::from_bytes(
                197,
                "InvalidIndexSpecificationOption",
                message,
            ));
        }
    }
    Ok(())
}

fn validate_fields(input: &Document) -> Result<()> {
    const FIELDS: &[&str] = &[
        "key",
        "name",
        "v",
        "unique",
        "sparse",
        "hidden",
        "background",
        "ns",
        "_id",
        "collation",
        "partialFilterExpression",
        "expireAfterSeconds",
        "storageEngine",
        "weights",
        "default_language",
        "language_override",
        "textIndexVersion",
        "2dsphereIndexVersion",
        geo::COARSEST,
        geo::FINEST,
        "bits",
        "min",
        "max",
        "bucketSize",
        "wildcardProjection",
        "columnstoreProjection",
        "prepareUnique",
        "clustered",
        "originalSpec",
        "dropDups",
    ];
    for field in input.keys() {
        if !field.as_str().is_some_and(|field| FIELDS.contains(&field)) {
            let mut message = format!(
                "The field '{field}' is not valid for an index specification. Specification: "
            )
            .into_bytes();
            crate::bson_diagnostic::document(&mut message, input)?;
            return Err(Error::from_bytes(
                197,
                "InvalidIndexSpecificationOption",
                message,
            ));
        }
    }
    Ok(())
}

fn normalize_base(input: &Document) -> Result<Document> {
    normalize_base_in(input, input)
}

fn normalize_base_in(input: &Document, context: &Document) -> Result<Document> {
    validate_fields(input).map_err(|error| specification_context(input, error))?;
    let mut pattern = None;
    let mut name = None;
    let mut version = 2;
    let mut options = Document::new();
    for (field, value) in input {
        match field.as_str() {
            Some("key") => {
                let value = value
                    .as_document()
                    .ok_or_else(|| wrong_type(field, "an object"))?;
                key_pattern(value, false)?;
                pattern = Some(value);
                options.insert(field, value.clone());
            }
            Some("name") => {
                let value = value
                    .as_str()
                    .ok_or_else(|| wrong_type(field, "a string"))?;
                name = Some(value);
                options.insert(field, value);
            }
            Some("v") => {
                if !numeric(value) {
                    return Err(wrong_type(field, "numeric"));
                }
                let value = number_double(value);
                if !value.is_finite()
                    || value.fract() != 0.0
                    || value < f64::from(i32::MIN)
                    || value > f64::from(i32::MAX)
                {
                    return Err(Error::bad_value("index version must be a 32-bit integer"));
                }
                let integer = value as i32;
                if !matches!(integer, 1 | 2) {
                    return Err(cannot_create("index version must be 1 or 2"));
                }
                version = integer;
            }
            Some("unique") | Some("sparse") | Some("background") => {
                let value = flag(value, field)?;
                if field != "unique" || value {
                    options.insert(field, value);
                }
            }
            Some("clustered") => clustered::field(input, value)?,
            Some("prepareUnique") => {
                let prepared = flag(value, field).map_err(|_| {
                    let mut message =
                        b"The field 'prepareUnique has value prepareUnique: ".to_vec();
                    if let Err(error) = crate::bson_diagnostic::value(&mut message, value) {
                        return error;
                    }
                    message.extend_from_slice(b", which is not convertible to bool");
                    let mut context = b"Error in specification ".to_vec();
                    if let Err(error) = crate::bson_diagnostic::document(&mut context, input) {
                        return error;
                    }
                    Error::from_bytes(14, "TypeMismatch", message).with_context_bytes(&context)
                })?;
                if prepared {
                    options.insert(field, true);
                }
            }
            Some("hidden") => {
                if wildcard::is_wildcard(input) && !matches!(value, Bson::Boolean(_)) {
                    return Err(specification_context(
                        input,
                        Error::new(
                            14,
                            "TypeMismatch",
                            format!(
                                "The field 'name' must be a bool, but got {}",
                                crate::command::bson_type_name(value)
                            ),
                        ),
                    ));
                }
                let value = value
                    .as_bool()
                    .ok_or_else(|| wrong_type(field, "a boolean"))?;
                if value {
                    options.insert(field, value);
                }
            }
            Some("ns") | Some("_id") => (),
            Some("wildcardProjection") => {
                wildcard::check_option(input, value)
                    .map_err(|error| specification_context(input, error))?;
                options.insert(field, value.clone());
            }
            // TTL validation follows ordinary index and _id-index validation.
            Some("expireAfterSeconds") => (),
            Some(name) if text::OPTIONS.contains(&name) && text::is_text(input) => {
                text::check_option(input, name, value)?;
            }
            Some(name @ (geo::COARSEST | geo::FINEST))
                if !input.get_document("key").is_ok_and(|keys| {
                    keys.values()
                        .any(|dir| matches!(dir.as_str(), Some("2dsphere" | "2dsphere_bucket")))
                }) =>
            {
                return Err(specification_context(
                    context,
                    Error::bad_value(format!("{name} requires a 2dsphere index")),
                ));
            }
            Some(name) if geo::OPTIONS.contains(&name) && geo::geographic(input) => {
                if !numeric(value) {
                    return Err(specification_context(
                        context,
                        Error::new(
                            14,
                            "TypeMismatch",
                            format!(
                                "The field '{name}' must be a number, but got {}",
                                crate::command::bson_type_name(value)
                            ),
                        ),
                    ));
                }
            }
            Some("collation") => ordering::check(input, value)?,
            Some("storageEngine") => {
                crate::storage_options::index(value)?;
                options.insert(field, value.clone());
            }
            Some("partialFilterExpression") => {
                let parsed = value
                    .as_document()
                    .ok_or_else(|| {
                        Error::new(
                            14,
                            "TypeMismatch",
                            format!(
                                "The field 'partialFilterExpression' must be an object, but got {}",
                                crate::command::bson_type_name(value)
                            ),
                        )
                    })
                    .and_then(crate::query::Query::parse_partial);
                parsed.map_err(|error| specification_context(input, error))?;
                options.insert(field, value.clone());
            }
            // These require their index-specific execution or validation before
            // a definition using them can enter the supported catalog.
            _ => {
                return Err(Error::unsupported(format!(
                    "index option {field} is not implemented"
                )))
            }
        }
    }
    if options.get_bool("unique").unwrap_or(false)
        && options.get_bool("prepareUnique").unwrap_or(false)
    {
        let mut message = b"Invalid index specification ".to_vec();
        crate::bson_diagnostic::document(&mut message, input)?;
        message.extend_from_slice(
            b"; cannot create an index with the 'unique' option and the 'prepareUnique' option",
        );
        return Err(Error::from_bytes(67, "CannotCreateIndex", message));
    }
    ordering::check_version(input, version)?;
    let pattern = match pattern {
        Some(pattern) => pattern,
        None => {
            let mut message = b"Error in specification ".to_vec();
            crate::bson_diagnostic::document(&mut message, input)?;
            message.extend_from_slice(b" :: caused by :: The 'key' field is a required property of an index specification");
            return Err(Error::from_bytes(9, "FailedToParse", message));
        }
    };
    let name = name.ok_or_else(|| Error::new(9, "FailedToParse", "index name is required"))?;
    if input.contains_key("clustered") {
        clustered::fields(input)?;
    }
    wildcard::validate(input, pattern, version).map_err(|error| {
        if error.code == 67 {
            error
        } else {
            specification_context(input, error)
        }
    })?;
    if pattern.len() == 1
        && pattern.contains_key("_id")
        && !hashed(input)
        && !geo::geographic(input)
        && !text::is_text(input)
    {
        if !input.contains_key("clustered") {
            identifier_fields(input, version)?;
        }
        identifier::key(pattern)?;
        return Ok(doc! {"v": version, "key": {"_id":1}, "name":"_id_"});
    }
    if name == "_id_" {
        let mut message = b"The index name '_id_' is reserved for the _id index, which must have key pattern {_id: 1}, found key: ".to_vec();
        crate::bson_diagnostic::document(&mut message, pattern)?;
        return Err(Error::from_bytes(2, "BadValue", message));
    }
    if name == "*" {
        return Err(Error::bad_value("The index name '*' is not valid."));
    }
    if name.is_empty() || name.contains('\0') {
        return Err(cannot_create("index name cannot be empty or contain NUL"));
    }
    let mut output = doc! {"v": version, "key": pattern.clone(), "name": name};
    for field in [
        "background",
        "unique",
        "hidden",
        "partialFilterExpression",
        "wildcardProjection",
        "storageEngine",
        "sparse",
        "prepareUnique",
    ] {
        if let Some(value) = options.remove(field) {
            output.insert(field, value);
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashed_definitions_match_reference() {
        let mut failures = Vec::new();
        let mut count = 0;
        for line in include_str!("../tests/fixtures/index_hashed_specs.tsv").lines() {
            let fields: Vec<_> = line.split('\t').collect();
            let input = crate::codec::decode(&unhex(fields[1])).unwrap();
            let actual = match normalize_command(&input) {
                Ok(spec) => doc! {"spec": spec},
                Err(error) => error.response(),
            };
            let expected = crate::codec::decode(&unhex(fields[2])).unwrap();
            if crate::codec::encode(&actual).unwrap() != crate::codec::encode(&expected).unwrap() {
                failures.push(format!(
                    "{}: input {input:?}; actual {actual:?}; expected {expected:?}",
                    fields[0]
                ));
            }
            count += 1;
        }
        assert_eq!(count, 204);
        assert!(
            failures.is_empty(),
            "{} hashed definition differences:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    fn unhex(text: &str) -> Vec<u8> {
        text.as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }

    #[test]
    fn partial_definitions_match_reference_bson_and_complete_errors() {
        let mut failures = Vec::new();
        for (label, fixture, expected_count) in [
            (
                "option",
                include_str!("../tests/fixtures/index_partial_specs.tsv"),
                933,
            ),
            (
                "edge",
                include_str!("../tests/fixtures/index_partial_edges.tsv"),
                546,
            ),
        ] {
            let mut count = 0;
            for line in fixture.lines() {
                let columns: Vec<_> = line.split('\t').collect();
                let input = crate::codec::decode(&unhex(columns[1])).unwrap();
                let actual = match normalize_command(&input) {
                    Ok(spec) => doc! {"spec": spec},
                    Err(error) => error.response(),
                };
                let expected = unhex(columns[2]);
                if crate::codec::encode(&actual).unwrap() != expected {
                    failures.push(format!(
                        "{label} {}: input {input:?}; actual {actual:?}; expected {:?}",
                        columns[0],
                        crate::codec::decode(&expected).unwrap()
                    ));
                }
                count += 1;
            }
            assert_eq!(count, expected_count);
        }
        assert!(
            failures.is_empty(),
            "{} partial specification differences:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    #[test]
    fn partial_validation_matches_collection_state_and_ttl_normalization() {
        let mut failures = Vec::new();
        let mut count = 0;
        for line in crate::test_fixture("index_partial_phases.tsv").lines() {
            let fields: Vec<_> = line.split('\t').collect();
            let input = crate::codec::decode(&unhex(fields[2])).unwrap();
            let actual = match CommandSpec::parse(&input)
                .and_then(|spec| spec.finish(fields[1] == "true"))
            {
                Ok(spec) => doc! {"spec": spec},
                Err(error) => error.response(),
            };
            let expected = crate::codec::decode(&unhex(fields[3])).unwrap();
            if crate::codec::encode(&actual).unwrap() != crate::codec::encode(&expected).unwrap() {
                failures.push(format!(
                    "{}: input {input:?}; actual {actual:?}; expected {expected:?}",
                    fields[0]
                ));
            }
            count += 1;
        }
        assert_eq!(count, 1440);
        assert!(
            failures.is_empty(),
            "{} partial phase differences:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    #[test]
    fn ttl_definitions_match_reference_bson_and_complete_errors() {
        let mut count = 0;
        for line in include_str!("../tests/fixtures/ttl_index_specs.tsv")
            .lines()
            .filter(|line| !line.starts_with('#') && !line.is_empty())
        {
            let columns: Vec<_> = line.split('\t').collect();
            let input = crate::codec::decode(&unhex(columns[1])).unwrap();
            let actual = match normalize_command(&input) {
                Ok(spec) => doc! {"spec": spec},
                Err(error) => error.response(),
            };
            assert_eq!(
                crate::codec::encode(&actual).unwrap(),
                unhex(columns[2]),
                "case {}: {input:?}, actual {actual:?}",
                columns[0]
            );
            count += 1;
        }
        assert_eq!(count, 192);
    }

    #[test]
    fn normalized_definitions_match_reference_bson_and_error_codes() {
        let mut count = 0;
        for line in include_str!("../tests/fixtures/index_specs.tsv")
            .lines()
            .filter(|line| !line.starts_with('#') && !line.is_empty())
        {
            let columns: Vec<_> = line.split('\t').collect();
            let input = crate::codec::decode(&unhex(columns[1])).unwrap();
            let expected = crate::codec::decode(&unhex(columns[2])).unwrap();
            match normalize(&input) {
                Ok(spec) => assert_eq!(
                    crate::codec::encode(&doc! {"spec":spec}).unwrap(),
                    unhex(columns[2]),
                    "case {}: {input:?}",
                    columns[0]
                ),
                Err(error) => {
                    assert_eq!(
                        Some(error.code),
                        expected.get_i32("code").ok(),
                        "case {}: {input:?}, {error:?}",
                        columns[0]
                    );
                    assert_eq!(
                        Some(error.name),
                        expected.get_str("codeName").ok(),
                        "case {}: {input:?}",
                        columns[0]
                    );
                }
            }
            count += 1;
        }
        assert_eq!(count, 192);
    }
}
