//! A query compiles against the version and language of its collection's
//! text index. The index supplies insensitive candidates. Matching can
//! additionally require original phrases and sensitive forms of the words.
use super::{index::Pattern, language::Language};
use crate::error::{Error, Result};
use bson::{Bson, Document};
use std::collections::BTreeSet;
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct Request {
    search: String,
    language: String,
    case: bool,
    diacritic: bool,
    compiled: Option<Arc<Search>>,
}

#[derive(Default)]
struct Terms {
    indexed: BTreeSet<String>,
    positive: BTreeSet<String>,
    negative: BTreeSet<String>,
    required: Vec<String>,
    excluded: Vec<String>,
    // Explain shows the user's phrase spelling before case or accent folding.
    phrases: Vec<(std::ops::Range<usize>, bool)>,
}

struct Search {
    pattern: Pattern,
    terms: Terms,
}

fn wrong_type(name: &str, value: &Bson, expected: &str) -> Error {
    Error::new(
        14,
        "TypeMismatch",
        format!(
            "\"{name}\" had the wrong type. Expected {expected}, found {}",
            crate::command::bson_type_name(value)
        ),
    )
}

impl Request {
    pub(crate) fn parse(input: &Bson) -> Result<Self> {
        let doc = input
            .as_document()
            .ok_or_else(|| Error::bad_value("$text expects an object"))?;
        let string = |name: &str| {
            doc.get(name)
                .map(|v| v.as_str().ok_or_else(|| wrong_type(name, v, "string")))
                .transpose()
        };
        let boolean = |name: &str| {
            doc.get(name).map_or(Ok(false), |v| {
                v.as_bool().ok_or_else(|| wrong_type(name, v, "bool"))
            })
        };
        let search = string("$search")?
            .ok_or_else(|| Error::new(4, "NoSuchKey", "Missing expected field \"$search\""))?;
        let language = string("$language")?.unwrap_or_default();
        let case = boolean("$caseSensitive")?;
        let diacritic = boolean("$diacriticSensitive")?;
        if doc.keys().any(|k| {
            !matches!(
                k.as_str(),
                Some("$search" | "$language" | "$caseSensitive" | "$diacriticSensitive")
            )
        }) {
            return Err(Error::bad_value("extra fields in $text"));
        }
        Ok(Self {
            search: search.into(),
            language: language.into(),
            case,
            diacritic,
            compiled: None,
        })
    }

    pub(crate) fn bind(&mut self, spec: &Document) -> Result<()> {
        let pattern = Pattern::new(spec)?.expect("text index");
        let version = pattern.version;
        let default = spec
            .get_str("default_language")
            .expect("text index language");
        let name = if self.language.is_empty() {
            default
        } else {
            &self.language
        };
        let lang = Language::for_version(name, version).ok_or_else(|| {
            Error::bad_value(format!(
                "unsupported language: \"{}\" for text index version {version}",
                name
            ))
        })?;
        if self.language.is_empty() {
            self.language = if version == 1 { default } else { lang.name() }.into();
        }
        let terms = self.parse_terms(lang, version)?;
        self.compiled = Some(Arc::new(Search { pattern, terms }));
        Ok(())
    }

    pub(crate) fn serialized(&self) -> Document {
        bson::doc! {"$search":&self.search,"$language":&self.language,"$caseSensitive":self.case,"$diacriticSensitive":self.diacritic}
    }

    pub(crate) fn diagnostic(&self) -> Vec<u8> {
        format!(
            "TEXT : query={}, language={}, caseSensitive={}, diacriticSensitive={}",
            self.search,
            self.language,
            u8::from(self.case),
            u8::from(self.diacritic)
        )
        .into_bytes()
    }

    fn parse_terms(&self, lang: Language, version: i32) -> Result<Terms> {
        let mut terms = Terms::default();
        let input = self.search.split('\0').next().unwrap_or_default();
        let mut start = 0;
        let mut quoted = false;
        let mut negated = false;
        // A leading minus applies up to the next whitespace boundary. All
        // positive words, even those in a phrase, participate in scoring.
        for (offset, c) in input.char_indices() {
            if c != '"' && (quoted || !c.is_ascii_whitespace()) {
                if !quoted && offset == start && c == '-' {
                    negated = true;
                }
                continue;
            }
            let part = &input[start..offset];
            if quoted {
                let phrase = lang.phrase(part, version, self.case, self.diacritic);
                terms.phrases.push((start..offset, negated));
                if negated {
                    terms.excluded.push(phrase);
                } else {
                    terms.required.push(phrase);
                }
            }
            if !(quoted && negated) {
                self.add_words(&mut terms, lang, version, part, negated)?;
            }
            if c == '"' {
                quoted = !quoted;
            }
            if !quoted {
                negated = false;
            }
            start = offset + c.len_utf8();
        }
        if !(quoted && negated) {
            self.add_words(&mut terms, lang, version, &input[start..], negated)?;
        }
        Ok(terms)
    }

    fn add_words(
        &self,
        terms: &mut Terms,
        lang: Language,
        version: i32,
        value: &str,
        negated: bool,
    ) -> Result<()> {
        if value.is_empty() || value == "-" {
            return Ok(());
        }
        crate::session_cache::check_interrupt()?;
        if negated {
            terms
                .negative
                .extend(lang.tokens(value, version, self.case, self.diacritic));
        } else {
            terms
                .indexed
                .extend(lang.tokens(value, version, false, false));
            if self.case || self.diacritic {
                terms
                    .positive
                    .extend(lang.tokens(value, version, self.case, self.diacritic));
            }
        }
        Ok(())
    }

    pub(crate) fn parsed_terms(&self) -> Result<Document> {
        let terms = &self
            .compiled
            .as_ref()
            .ok_or_else(|| Error::new(27, "IndexNotFound", "text index required for $text query"))?
            .terms;
        let phrases = |negative: bool| -> Vec<_> {
            terms
                .phrases
                .iter()
                .filter(|(_, negated)| *negated == negative)
                .map(|(range, _)| Bson::String(self.search[range.clone()].to_owned()))
                .collect()
        };
        let words = if self.case || self.diacritic {
            &terms.positive
        } else {
            &terms.indexed
        };
        Ok(bson::doc! {
            "terms": words.iter().cloned().collect::<Vec<_>>(),
            "negatedTerms": terms.negative.iter().cloned().collect::<Vec<_>>(),
            "phrases": phrases(false), "negatedPhrases": phrases(true),
        })
    }

    pub(crate) fn indexed_terms(&self) -> impl Iterator<Item = Bson> + '_ {
        let search = self.compiled.as_ref().expect("bound text query");
        search
            .terms
            .indexed
            .iter()
            .map(|word| super::index::stored_term(word.clone(), search.pattern.version))
    }

    pub(crate) fn score(&self, doc: &Document) -> Result<Option<f64>> {
        let search = self.compiled.as_ref().ok_or_else(|| {
            Error::new(27, "IndexNotFound", "text index required for $text query")
        })?;
        let Search { pattern, terms } = search.as_ref();
        if terms.indexed.is_empty() {
            return Ok(None);
        }
        let scores = pattern.scores(doc)?;
        let score: f64 = scores
            .iter()
            .filter(|(word, _)| terms.indexed.contains(*word))
            .map(|(_, s)| s)
            .sum();
        if score == 0. {
            return Ok(None);
        }
        let sensitive = self.case || self.diacritic;
        let phrases = !terms.required.is_empty() || !terms.excluded.is_empty();
        if !sensitive && terms.negative.iter().any(|w| scores.contains_key(w)) {
            return Ok(None);
        }
        if !phrases && !sensitive {
            return Ok(Some(score));
        }
        let mut matched = !sensitive;
        let mut rejected = false;
        let mut found = vec![false; terms.required.len()];
        pattern.strings(doc, &mut |text, lang, _| {
            if rejected {
                return Ok(());
            }
            if sensitive {
                for word in lang.tokens(text, pattern.version, self.case, self.diacritic) {
                    matched |= terms.positive.contains(&word);
                    if terms.negative.contains(&word) {
                        rejected = true;
                        return Ok(());
                    }
                }
            }
            if phrases {
                let haystack = lang.phrase(text, pattern.version, self.case, self.diacritic);
                for (seen, needle) in found.iter_mut().zip(&terms.required) {
                    *seen |= haystack.contains(needle);
                }
                rejected = terms
                    .excluded
                    .iter()
                    .any(|phrase| haystack.contains(phrase));
            }
            Ok(())
        })?;
        Ok((matched && !rejected && found.iter().all(|seen| *seen)).then_some(score))
    }
}
