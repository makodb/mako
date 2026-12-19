//! Immutable per-operation collation. A cursor retains its collator across
//! batches, including continuations on another worker. The scoped binding
//! exposes the same ordering to recursive BSON and expression comparators.
use crate::error::{Error, Result};
use bson::{Bson, Document};
use mako_mongodb_collation::{CaseFirst, Collator, Options};
use std::{cell::RefCell, cmp::Ordering, marker::PhantomData, rc::Rc, sync::Arc};

const VERSION: &str = "57.1";

#[derive(Clone, Debug, Default)]
pub(crate) struct Collation {
    locale: Option<Arc<Locale>>,
    // The primary index always uses the collection's default, even when
    // a statement explicitly selects a different locale.
    identifier: Option<Arc<Locale>>,
    // A find command can inherit a comparison order while retaining an
    // empty collation field for index-filter matching and targeted clears.
    inherited: bool,
}

#[derive(Debug)]
struct Locale {
    collator: Collator,
    requested: Options,
    spec: Document,
    cache_key: Arc<[u8]>,
}

thread_local! {
    static ACTIVE: RefCell<Collation> = const { RefCell::new(Collation { locale: None, identifier: None, inherited: false }) };
    // Catalog lookups and FETCH can reopen the same index for each row.
    // Share only successfully initialized, immutable handles. An evicted
    // handle remains valid for cursors that still own it.
    static RECENT: RefCell<std::collections::VecDeque<Arc<Locale>>> =
        const { RefCell::new(std::collections::VecDeque::new()) };
}

#[must_use]
pub(crate) struct Scope(Collation, PhantomData<Rc<()>>);

impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.replace(std::mem::take(&mut self.0));
    }
}

pub(crate) fn current() -> Collation {
    ACTIVE.with_borrow(Clone::clone)
}

pub(crate) fn simple() -> bool {
    ACTIVE.with_borrow(|current| current.locale.is_none())
}

pub(crate) fn key_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(text, "{byte:02x}").expect("write to string");
    }
    text
}

pub(crate) fn cache_key() -> Option<Arc<[u8]>> {
    ACTIVE.with_borrow(|current| {
        current
            .locale
            .as_ref()
            .map(|locale| locale.cache_key.clone())
    })
}

pub(crate) fn inherited() -> bool {
    ACTIVE.with_borrow(|current| current.inherited)
}

pub(crate) fn matches_identifier() -> bool {
    ACTIVE.with_borrow(|current| match (&current.locale, &current.identifier) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a.spec == b.spec,
        _ => false,
    })
}

pub(crate) fn identifier_spec() -> Document {
    let mut spec = crate::catalog::Collection::identifier_index_spec();
    ACTIVE.with_borrow(|current| {
        if let Some(locale) = &current.identifier {
            spec.insert("collation", &locale.spec);
        }
    });
    spec
}

/// Index metadata describes the physical key even if the operation overrides
/// the collection default and applies its predicate after fetching the row.
pub(crate) fn identifier_key(id: &Bson) -> Result<Document> {
    let value = match current().identifier {
        Some(locale) => {
            let _scope = Collation {
                locale: Some(locale),
                identifier: None,
                inherited: false,
            }
            .enter();
            comparison_value(id)?
        }
        None => id.clone(),
    };
    Ok(bson::doc! {"_id": value})
}

pub(crate) fn description() -> Document {
    current()
        .spec()
        .cloned()
        .unwrap_or_else(|| bson::doc! {"locale":"simple"})
}

pub(crate) fn matches_index(index: &Document) -> bool {
    ACTIVE.with_borrow(|current| current.spec() == index.get_document("collation").ok())
}

pub(crate) fn compare(left: &[u8], right: &[u8]) -> Result<Ordering> {
    ACTIVE.with_borrow(|active| match &active.locale {
        None => Ok(left.cmp(right)),
        Some(locale) => locale.collator.compare(left, right).map_err(icu_error),
    })
}

pub(crate) fn string_key(value: &[u8]) -> Result<Vec<u8>> {
    ACTIVE.with_borrow(|active| match &active.locale {
        None => Ok(value.to_vec()),
        Some(locale) => locale
            .collator
            .sort_key(&String::from_utf8_lossy(value))
            .map_err(icu_error),
    })
}

fn icu_error(error: mako_mongodb_collation::Error) -> Error {
    Error::bad_value(format!("ICU collation error: {error:?}"))
}

/// Preserve BSON field names and types. Only string values contribute
/// locale-specific bytes to equality and sort keys.
pub(crate) fn comparison_value(value: &Bson) -> Result<Bson> {
    Ok(match value {
        Bson::Document(document) => Bson::Document(
            document
                .iter()
                .map(|(name, value)| Ok((name.clone(), comparison_value(value)?)))
                .collect::<Result<_>>()?,
        ),
        Bson::Array(values) => {
            Bson::Array(values.iter().map(comparison_value).collect::<Result<_>>()?)
        }
        value if crate::compare::rank(value) == 15 => {
            Bson::from_string_bytes(string_key(crate::legacy_value::text(value).unwrap())?)
        }
        value => value.clone(),
    })
}

/// This is distinct from the physical encoding of a binary index. A query
/// may explicitly request another locale without changing its storage.
pub(crate) fn key(value: &Bson) -> Result<Vec<u8>> {
    if simple() {
        crate::ordered_key::encode(value)
    } else {
        crate::ordered_key::encode(&comparison_value(value)?)
    }
}

impl Collation {
    pub(crate) fn with_identifier(mut self, physical: Self) -> Self {
        self.identifier = physical.locale;
        self
    }

    /// Aggregation supplies the effective collation when it builds the
    /// underlying find, even if the user omitted the field.
    pub(crate) fn for_pipeline(mut self) -> Self {
        self.inherited = false;
        self
    }

    pub(crate) fn enter(&self) -> Scope {
        Scope(ACTIVE.replace(self.clone()), PhantomData)
    }

    pub(crate) fn spec(&self) -> Option<&Document> {
        self.locale.as_ref().map(|value| &value.spec)
    }

    pub(crate) fn resolve(&self, requested: Option<&Document>) -> Result<Self> {
        let requested = requested.filter(|spec| !spec.is_empty());
        let locale = match requested {
            Some(spec) => Self::parse(spec)?.locale,
            None => self.locale.clone(),
        };
        Ok(Self {
            inherited: requested.is_none() && locale.is_some(),
            locale,
            identifier: self.locale.clone(),
        })
    }

    pub(crate) fn for_index(index: &Document) -> Result<Self> {
        Self::for_read(index.get_document("collation").ok())
    }

    pub(crate) fn for_read(spec: Option<&Document>) -> Result<Self> {
        match spec {
            Some(spec) if !spec.is_empty() => Self::parse(spec),
            _ => Ok(Self::default()),
        }
    }

    pub(crate) fn parse(document: &Document) -> Result<Self> {
        let (locale, version, options) = parse_idl(document, "collation")?;
        if locale == "simple" {
            return Ok(Self::default());
        }
        if version.is_none_or(|v| v == VERSION) {
            if let Some(found) = RECENT.with_borrow(|entries| {
                entries
                    .iter()
                    .find(|entry| {
                        entry.requested == options && entry.spec.get_str("locale") == Ok(locale)
                    })
                    .cloned()
            }) {
                return Ok(Self {
                    locale: Some(found),
                    identifier: None,
                    inherited: false,
                });
            }
        }
        if locale.is_empty() {
            return Err(invalid_spec(
                document,
                "Field 'locale' cannot be the empty string in: ",
            )?);
        }
        if locale.contains('\0') {
            return Err(invalid_spec(
                document,
                "Field 'locale' cannot contain null byte. Collation spec: ",
            )?);
        }
        // Never submit rule data or unbounded locale keywords to ICU.
        let collator = if locale.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'@' | b'=' | b'.' | b';')
        }) {
            let mut validate = options;
            validate.strength = validate.strength.max(1);
            Collator::open(locale, validate).ok()
        } else {
            None
        };
        let valid = collator
            .as_ref()
            .and_then(|c| c.valid_locale().ok())
            .unwrap_or("");
        // MongoDB's locale catalog includes Afrikaans even when the stock
        // ICU 57 data resolves its default collation to the root rules.
        let af = valid == "root" && locale == "af";
        if !af && (valid != locale || valid == "root") {
            let mut message = b"Field 'locale' is invalid in: ".to_vec();
            crate::bson_diagnostic::document(&mut message, document)?;
            if !valid.is_empty() && valid != "root" {
                message.extend_from_slice(format!(". Did you mean '{valid}'?").as_bytes());
            }
            return Err(Error::from_bytes(2, "BadValue", message));
        }
        let collator = collator.expect("valid locale");
        if let Some(version) = version.filter(|v| *v != VERSION) {
            let mut message = format!("Requested collation version {version} but the only available collator version was {VERSION}. Requested collation spec: ").into_bytes();
            crate::bson_diagnostic::document(&mut message, document)?;
            return Err(Error::from_bytes(
                161,
                "IncompatibleCollationVersion",
                message,
            ));
        }
        if options.strength == 0 {
            return Err(invalid_option("collation.strength", "0"));
        }
        let backwards = collator.backwards().map_err(icu_error)?;
        if backwards && options.strength == 1 {
            return Err(invalid_spec(
                document,
                "'backwards' is invalid with 'strength' of 1 in: ",
            )?);
        }
        let case_first = collator.case_first().map_err(icu_error)?;
        let shifted = collator.shifted().map_err(icu_error)?;
        let normalization = collator.normalization().map_err(icu_error)?;
        if case_first != CaseFirst::Off && !options.case_level && options.strength < 3 {
            return Err(invalid_spec(document, "'caseFirst' is invalid unless 'caseLevel' is on or 'strength' is greater than 2 in: ")?);
        }
        let spec = bson::doc! {
            "locale": locale,
            "caseLevel": options.case_level,
            "caseFirst": match case_first {
                CaseFirst::Off => "off",
                CaseFirst::Lower => "lower",
                CaseFirst::Upper => "upper",
            },
            "strength": i32::from(options.strength),
            "numericOrdering": options.numeric,
            "alternate": if shifted { "shifted" } else { "non-ignorable" },
            "maxVariable": if options.space_only { "space" } else { "punct" },
            "normalization": normalization,
            "backwards": backwards,
            "version": VERSION
        };
        let entry = Arc::new(Locale {
            collator,
            requested: options,
            cache_key: crate::codec::encode(&spec)?.into(),
            spec,
        });
        RECENT.with_borrow_mut(|entries| {
            if entries.len() >= 16 {
                entries.pop_back();
            }
            entries.push_front(entry.clone());
        });
        Ok(Self {
            locale: Some(entry),
            identifier: None,
            inherited: false,
        })
    }
}

fn invalid_spec(document: &Document, prefix: &str) -> Result<Error> {
    let mut message = prefix.as_bytes().to_vec();
    crate::bson_diagnostic::document(&mut message, document)?;
    Ok(Error::from_bytes(2, "BadValue", message))
}

fn invalid_option(field: &str, value: &str) -> Error {
    Error::bad_value(format!(
        "Enumeration value '{value}' for field '{field}' is not a valid value."
    ))
}

/// The create command passes its typed IDL object to ICU, with several
/// defaults already specified. In contrast, a query may inherit those
/// options from the requested locale.
pub(crate) fn creation_spec(document: &Document, path: &str) -> Result<Option<Document>> {
    let normalized = creation_options(document, path)?;
    Ok(Collation::parse(&normalized)?.spec().cloned())
}

/// The create command reports typed request defaults in conflicts, before
/// the server adds its ICU version and any locale-specific options.
pub(crate) fn creation_options(document: &Document, path: &str) -> Result<Document> {
    let (locale, version, options) = parse_idl(document, path)?;
    let mut normalized = bson::doc! {
        "locale":locale,
        "caseLevel": options.case_level,
        "caseFirst": match options.case_first.unwrap_or(CaseFirst::Off) {
            CaseFirst::Off => "off",
            CaseFirst::Lower => "lower",
            CaseFirst::Upper => "upper",
        },
        "strength":i32::from(options.strength),
        "numericOrdering":options.numeric,
        "alternate":if options.shifted.unwrap_or(false) { "shifted" } else { "non-ignorable" },
        "maxVariable": if options.space_only { "space" } else { "punct" },
        "normalization": options.normalization.unwrap_or(false),
    };
    if let Some(backwards) = options.backwards {
        normalized.insert("backwards", backwards);
    }
    if let Some(version) = version {
        normalized.insert("version", version);
    }
    Ok(normalized)
}

/// Find requires an object even for an explicit null. The aggregation IDL
/// treats null and undefined as an omitted optional object. Validate the
/// object's contents only after the remaining command envelope is parsed.
pub(crate) fn read_option(value: Option<&Bson>, find: bool) -> Result<Option<&Document>> {
    match value {
        None => Ok(None),
        Some(Bson::Document(spec)) => Ok(Some(spec)),
        Some(Bson::Null | Bson::Undefined) if !find => Ok(None),
        Some(value) => Err(Error::new(
            14,
            "TypeMismatch",
            if find {
                "Expected field collationto be of type object".to_owned()
            } else {
                format!("BSON field 'aggregate.collation' is the wrong type '{}', expected type 'object'",
                    crate::command::bson_type_name(value))
            },
        )),
    }
}

fn parse_idl<'a>(
    document: &'a Document,
    path: &str,
) -> Result<(&'a str, Option<&'a str>, Options)> {
    let mut locale = None;
    let mut version = None;
    let mut options = Options::default();
    for (field, value) in document {
        let Some(name) = field.as_str() else {
            return Err(crate::ddl_request::unknown(path, field));
        };
        let kind = crate::command::bson_type_name(value);
        let type_error = |expected: &str| {
            Error::new(
                14,
                "TypeMismatch",
                format!(
                    "BSON field '{path}.{name}' is the wrong type '{kind}', expected {expected}"
                ),
            )
        };
        // Optional booleans encoded with the special 'backwards' parser
        // reject an explicit null. Other IDL fields treat it as absent.
        let absent = matches!(value, Bson::Null | Bson::Undefined);
        match name {
            "locale" | "version" | "caseFirst" | "alternate" | "maxVariable" => {
                if absent {
                    continue;
                }
                let Bson::String(text) = value else {
                    return Err(type_error("type 'string'"));
                };
                match (name, text.as_str()) {
                    ("locale", s) => locale = Some(s),
                    ("version", s) => version = Some(s),
                    ("caseFirst", "upper") => options.case_first = Some(CaseFirst::Upper),
                    ("caseFirst", "lower") => options.case_first = Some(CaseFirst::Lower),
                    ("caseFirst", "off") => options.case_first = Some(CaseFirst::Off),
                    ("alternate", "shifted" | "non-ignorable") => {
                        options.shifted = Some(text == "shifted")
                    }
                    ("maxVariable", "space" | "punct") => options.space_only = text == "space",
                    _ => return Err(invalid_option(&format!("{path}.{name}"), text)),
                }
            }
            "caseLevel" | "normalization" | "numericOrdering" if absent => (),
            "caseLevel" | "normalization" | "numericOrdering" => {
                let flag = value.as_bool().ok_or_else(|| type_error("type 'bool'"))?;
                match name {
                    "caseLevel" => options.case_level = flag,
                    "normalization" => options.normalization = Some(flag),
                    _ => options.numeric = flag,
                }
            }
            "backwards" => {
                options.backwards = Some(value.as_bool().ok_or_else(|| {
                    Error::new(
                        14,
                        "TypeMismatch",
                        format!("Field 'backwards' should be a boolean value, but found: {kind}"),
                    )
                })?);
            }
            "strength" if absent => (),
            "strength" => {
                let strength = crate::key::numeric_i32(value)?
                    .ok_or_else(|| type_error("types '[double, decimal, long, int']"))?;
                if !(0..=5).contains(&strength) {
                    let limit = if strength < 0 { ">= 0" } else { "<= 5" };
                    return Err(Error::bad_value(format!(
                        "BSON field 'strength' value must be {limit}, actual value '{strength}'"
                    )));
                }
                options.strength = strength as u8;
            }
            _ => return Err(crate::ddl_request::unknown(path, field)),
        }
    }
    let locale = locale.ok_or_else(|| {
        Error::new(
            40414,
            "IDLFailedToParse",
            format!("BSON field '{path}.locale' is missing but a required field"),
        )
    })?;
    Ok((locale, version, options))
}

#[cfg(test)]
mod storage_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use bson::doc;

    #[test]
    fn cached_collators_do_not_skip_validation_or_override_locale_defaults() {
        let english = doc! {"locale":"en","strength":1};
        let first = Collation::parse(&english).unwrap();
        let again = Collation::parse(&english).unwrap();
        assert!(Arc::ptr_eq(
            first.locale.as_ref().unwrap(),
            again.locale.as_ref().unwrap()
        ));
        for (key, value, code) in [
            ("version", Bson::String("5.0".into()), 161),
            ("caseLevel", Bson::Int32(1), 14),
        ] {
            let mut invalid = english.clone();
            invalid.insert(key, value);
            assert_eq!(Collation::parse(&invalid).unwrap_err().code, code);
        }
        let upper = Collation::parse(&doc! {"locale":"da"}).unwrap();
        let off = Collation::parse(&doc! {"locale":"da", "caseFirst":"off"}).unwrap();
        assert_ne!(upper.spec(), off.spec());
        let _scope = first.enter();
        for locale in ["de", "ja", "fr", "es", "sv", "it", "en", "he", "tr"] {
            for strength in [2, 3, 4] {
                Collation::parse(&doc! {"locale":locale,"strength":strength}).unwrap();
            }
        }
        assert_eq!(RECENT.with_borrow(|entries| entries.len()), 16);
        assert_eq!(compare(b"A", b"a").unwrap(), Ordering::Equal);
    }

    #[test]
    fn nested_operations_restore_their_collation_after_errors() {
        assert!(simple());
        let english = Collation::parse(&doc! {"locale":"en", "strength":1}).unwrap();
        let _guard = english.enter();
        let check = || -> Result<()> {
            assert_eq!(compare(b"A", b"a")?, Ordering::Equal);
            let _binary = Collation::default().enter();
            assert_ne!(compare(b"A", b"a")?, Ordering::Equal);
            Collation::parse(&doc! {"locale":"invalid_locale"})?;
            Ok(())
        };
        assert_eq!(check().unwrap_err().code, 2);
        assert_eq!(compare(b"A", b"a").unwrap(), Ordering::Equal);
        drop(_guard);
        assert!(simple());
    }

    #[test]
    fn cursor_collation_is_independent_of_the_executing_thread() {
        let locale =
            Collation::parse(&doc! {"locale":"fr_CA","strength":1,"backwards":false}).unwrap();
        let other = locale.clone();
        let worker = std::thread::spawn(move || {
            assert!(simple());
            let _guard = other.enter();
            assert_eq!(
                key(&Bson::String("é".into())).unwrap(),
                key(&Bson::String("E".into())).unwrap()
            );
        });
        let _guard = locale.enter();
        let left = Bson::Document(doc! {"field":["é"]});
        let right = Bson::Document(doc! {"field":["e"]});
        let renamed = Bson::Document(doc! {"FIELD":["e"]});
        assert_eq!(key(&left).unwrap(), key(&right).unwrap());
        assert_ne!(key(&left).unwrap(), key(&renamed).unwrap());
        worker.join().unwrap();
    }
}
