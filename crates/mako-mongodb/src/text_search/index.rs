//! Text fields are sparse by construction. The physical key contains
//! one term and its per-document score, surrounded by the scalar columns
//! of a compound index. Both index builds and writes use this tokenizer.
use super::language::Language;
use crate::error::{Error, Result};
use bson::{Bson, Document, FieldName, FieldPath};
use std::collections::BTreeMap;

/// The prefix length is measured in bytes. Even if the cut splits a UTF-8
/// character, the ordered key must preserve those bytes. Match phrases and
/// compute term frequencies with the original, unabridged token.
pub(super) fn stored_term(word: String, version: i32) -> Bson {
    let (keep, suffix) = match version {
        2 if word.len() > 32 => {
            use std::fmt::Write;
            let hash = murmur3::murmur3_x64_128(&mut word.as_bytes(), 0).expect("slice reader");
            let mut hex = String::with_capacity(32);
            for byte in hash.to_le_bytes() {
                write!(&mut hex, "{byte:02x}").expect("string writer");
            }
            (32, hex)
        }
        3 if word.len() > 224 => {
            let mut digest = crate::md5::Md5::new();
            digest.update(word.as_bytes());
            (224, digest.hex())
        }
        _ => return Bson::String(word),
    };
    let mut bytes = Vec::with_capacity(keep + suffix.len());
    bytes.extend_from_slice(&word.as_bytes()[..keep]);
    bytes.extend_from_slice(suffix.as_bytes());
    Bson::from_string_bytes(bytes)
}

#[derive(Default)]
struct Node {
    weight: Option<i32>,
    children: BTreeMap<FieldName, Node>,
}

pub(crate) struct Pattern {
    fields: Node,
    wildcard: bool,
    language: Language,
    language_field: FieldName,
    pub(super) version: i32,
    pub(crate) term: usize,
}

impl Pattern {
    pub(crate) fn new(spec: &Document) -> Result<Option<Self>> {
        if !super::catalog::is_text(spec) {
            return Ok(None);
        }
        let invalid = || Error::new(1, "InternalError", "invalid stored text index");
        let mut fields = Node::default();
        let weights = spec.get_document("weights").map_err(|_| invalid())?;
        let wildcard = weights.contains_key("$**");
        for (field, weight) in weights {
            let mut node = &mut fields;
            for part in field.split('.') {
                node = node.children.entry(part).or_default();
            }
            node.weight = Some(weight.as_i32().ok_or_else(invalid)?);
        }
        let version = spec.get_i32("textIndexVersion").map_err(|_| invalid())?;
        let language = Language::for_version(
            spec.get_str("default_language").map_err(|_| invalid())?,
            version,
        )
        .ok_or_else(invalid)?;
        let language_field = spec
            .get_str("language_override")
            .map_err(|_| invalid())?
            .into();
        let term = spec
            .get_document("key")
            .unwrap()
            .keys()
            .position(|k| k == "_fts")
            .ok_or_else(invalid)?;
        Ok(Some(Self {
            fields,
            wildcard,
            language,
            language_field,
            version,
            term,
        }))
    }

    fn override_language(&self, doc: &Document, fallback: Language) -> Result<Language> {
        let Some(value) = doc.get(&self.language_field) else {
            return Ok(fallback);
        };
        let Some(name) = value.as_str() else {
            return Err(Error::new(
                17261,
                "Location17261",
                "found language override field in document with non-string type",
            ));
        };
        Language::for_version(name, self.version).ok_or_else(|| {
            Error::new(
                17262,
                "Location17262",
                format!("language override unsupported: {name}"),
            )
        })
    }

    fn visit_object<'a>(
        &self,
        doc: &'a Document,
        node: Option<&Node>,
        language: Language,
        emit: &mut impl FnMut(&'a str, Language, i32) -> Result<()>,
    ) -> Result<()> {
        let language = self.override_language(doc, language)?;
        for (name, value) in doc {
            crate::session_cache::check_interrupt()?;
            if self.wildcard && name == &self.language_field {
                continue;
            }
            let child = node.and_then(|n| n.children.get(name));
            if child.is_some() || self.wildcard {
                self.visit_value(value, child, language, false, emit)?;
            }
        }
        Ok(())
    }

    fn visit_value<'a>(
        &self,
        value: &'a Bson,
        node: Option<&Node>,
        language: Language,
        in_array: bool,
        emit: &mut impl FnMut(&'a str, Language, i32) -> Result<()>,
    ) -> Result<()> {
        match value {
            Bson::String(text) => {
                if let Some(weight) = node.and_then(|n| n.weight).or(self.wildcard.then_some(1)) {
                    emit(text, language, weight)?;
                }
            }
            Bson::Document(doc)
                if self.wildcard || node.is_some_and(|n| !n.children.is_empty()) =>
            {
                self.visit_object(doc, node, language, emit)?;
            }
            Bson::Array(array) if !in_array || self.wildcard => {
                for element in array {
                    crate::session_cache::check_interrupt()?;
                    self.visit_value(element, node, language, true, emit)?;
                }
            }
            _ => (),
        }
        Ok(())
    }

    pub(super) fn strings<'a>(
        &self,
        doc: &'a Document,
        emit: &mut impl FnMut(&'a str, Language, i32) -> Result<()>,
    ) -> Result<()> {
        self.visit_object(doc, Some(&self.fields), self.language, emit)
    }

    pub(super) fn scores(&self, doc: &Document) -> Result<BTreeMap<String, f64>> {
        let mut output = BTreeMap::new();
        self.strings(doc, &mut |text, lang, weight| {
            let text = text.split('\0').next().unwrap_or_default();
            let mut counts = BTreeMap::<String, u32>::new();
            let mut total = 0u32;
            for word in lang.tokens(text, self.version, false, false) {
                crate::session_cache::check_interrupt()?;
                *counts.entry(word).or_default() += 1;
                total += 1;
            }
            for (word, count) in counts {
                // Each repetition contributes half the previous amount.
                // The density component is per string, including in arrays.
                let frequency = 2. - 2.0f64.powi(1 - count as i32);
                let density = 0.5 * (1. + f64::from(count) / f64::from(total));
                let exact = if word.eq_ignore_ascii_case(text) {
                    1.1
                } else {
                    1.
                };
                let score = f64::from(weight) * frequency * density * exact;
                *output.entry(word).or_insert(0.) += score;
            }
            Ok(())
        })?;
        Ok(output)
    }

    pub(crate) fn keys(
        &self,
        doc: &Document,
        fields: &[(Vec<FieldName>, bool)],
        mut visitor: impl FnMut(&[Bson]) -> Result<bool>,
    ) -> Result<()> {
        let mut components = Vec::with_capacity(fields.len());
        for (i, (parts, _)) in fields.iter().enumerate() {
            if i == self.term || i == self.term + 1 {
                components.push(Bson::Null);
                continue;
            }
            let mut value = doc.get(&parts[0]);
            for part in &parts[1..] {
                if matches!(value, Some(Bson::Array(_))) {
                    break;
                }
                value = value
                    .and_then(Bson::as_document)
                    .and_then(|obj| obj.get(part));
            }
            if matches!(value, Some(Bson::Array(_))) {
                let mut message = format!(
                    "Field '{}' of text index contains an array in document: ",
                    parts.join_names(".")
                )
                .into_bytes();
                crate::bson_diagnostic::document(&mut message, doc)?;
                return Err(Error::from_bytes(201, "CannotBuildIndexKeys", message));
            }
            components.push(value.cloned().unwrap_or(Bson::Null));
        }
        for (word, score) in self.scores(doc)? {
            crate::session_cache::check_interrupt()?;
            components[self.term] = stored_term(word, self.version);
            components[self.term + 1] = Bson::Double(score);
            if !visitor(&components)? {
                break;
            }
        }
        Ok(())
    }
}
