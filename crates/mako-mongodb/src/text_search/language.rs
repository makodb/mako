//! Text index v3 uses the Unicode 8 simple fold and delimiter sets. Older
//! catalogs use ASCII folding and do not remove diacritics.
use super::unicode8::{BASES, DELIMITERS, FOLDS, MARKS};
use rust_stemmers::{Algorithm, Stemmer};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

type Ranges = &'static [(u32, u32, i32)];

fn lookup(c: char, table: Ranges) -> Option<char> {
    let cp = u32::from(c);
    let index = table.partition_point(|&(_, end, _)| end < cp);
    let &(start, _, offset) = table.get(index)?;
    if cp < start {
        return None;
    }
    char::from_u32((cp as i32 + offset) as u32)
}

fn strip(c: char) -> Option<char> {
    if c.is_ascii() {
        return Some(c);
    }
    if lookup(c, MARKS).is_some() {
        return None;
    }
    Some(lookup(c, BASES).unwrap_or(c))
}

fn stop_words(language: &str) -> &'static HashSet<&'static str> {
    static WORDS: OnceLock<HashMap<&str, HashSet<&str>>> = OnceLock::new();
    static EMPTY: OnceLock<HashSet<&str>> = OnceLock::new();
    let words = WORDS.get_or_init(|| {
        include_str!("stopwords.txt")
            .lines()
            .map(|line| {
                let mut words = line.split_whitespace();
                (words.next().unwrap(), words.collect())
            })
            .collect()
    });
    words
        .get(language)
        .unwrap_or_else(|| EMPTY.get_or_init(HashSet::new))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Language {
    name: &'static str,
    algorithm: Option<Algorithm>,
}

impl Language {
    pub(super) const NONE: Self = Self {
        name: "none",
        algorithm: None,
    };

    pub(super) fn parse(s: &str) -> Option<Self> {
        use Algorithm::*;
        let (name, algorithm) = match s.to_ascii_lowercase().as_str() {
            "none" => return Some(Self::NONE),
            "danish" | "da" => ("danish", Danish),
            "dutch" | "nl" => ("dutch", Dutch),
            "english" | "en" => ("english", English),
            "finnish" | "fi" => ("finnish", Finnish),
            "french" | "fr" => ("french", French),
            "german" | "de" => ("german", German),
            "hungarian" | "hu" => ("hungarian", Hungarian),
            "italian" | "it" => ("italian", Italian),
            "norwegian" | "nb" => ("norwegian", Norwegian),
            "portuguese" | "pt" => ("portuguese", Portuguese),
            "romanian" | "ro" => ("romanian", Romanian),
            "russian" | "ru" => ("russian", Russian),
            "spanish" | "es" => ("spanish", Spanish),
            "swedish" | "sv" => ("swedish", Swedish),
            "turkish" | "tr" => ("turkish", Turkish),
            _ => return None,
        };
        Some(Self {
            name,
            algorithm: Some(algorithm),
        })
    }

    /// V1 passes names directly to the stemmer. Short and ISO-639-2
    /// aliases can stem words but do not select a stop-word dictionary.
    /// Unknown and mixed-case names have no language processing.
    pub(super) fn for_version(name: &str, version: i32) -> Option<Self> {
        if version != 1 {
            return Self::parse(name);
        }
        if name.bytes().any(|c| c.is_ascii_uppercase()) || name == "nb" {
            return Some(Self::NONE);
        }
        let alias = match name {
            "dan" => "da",
            "dut" | "nld" => "nl",
            "eng" => "en",
            "fin" => "fi",
            "fre" | "fra" => "fr",
            "deu" | "ger" => "de",
            "hun" => "hu",
            "ita" => "it",
            "no" | "nor" => "nb",
            "por" => "pt",
            "ron" | "rum" => "ro",
            "rus" => "ru",
            "spa" => "es",
            "swe" => "sv",
            "tur" => "tr",
            _ => name,
        };
        let mut language = Self::parse(alias).unwrap_or(Self::NONE);
        if language.name != name {
            language.name = "none";
        }
        Some(language)
    }

    pub(super) fn name(self) -> &'static str {
        self.name
    }

    fn fold(self, c: char, version: i32) -> char {
        if version >= 3 && self.algorithm == Some(Algorithm::Turkish) {
            match c {
                'I' => return 'ı',
                'İ' => return 'i',
                _ => (),
            }
        }
        if version < 3 || c.is_ascii() {
            c.to_ascii_lowercase()
        } else {
            lookup(c, FOLDS).unwrap_or(c)
        }
    }

    fn delimiter(self, c: char, version: i32) -> bool {
        if c == '\'' && self.name == "english" {
            return false;
        }
        if c.is_ascii() {
            return c.is_ascii_whitespace() || c.is_ascii_punctuation() && c != '_';
        }
        version >= 3 && lookup(c, DELIMITERS).is_some()
    }

    pub(super) fn phrase(self, text: &str, version: i32, case: bool, diacritic: bool) -> String {
        text.split('\0')
            .next()
            .unwrap_or_default()
            .chars()
            .filter_map(|c| {
                let c = if case { c } else { self.fold(c, version) };
                if version < 3 || diacritic {
                    Some(c)
                } else {
                    strip(c)
                }
            })
            .collect()
    }

    pub(super) fn tokens<'a>(
        self,
        text: &'a str,
        version: i32,
        case_sensitive: bool,
        diacritic_sensitive: bool,
    ) -> impl Iterator<Item = String> + 'a {
        let stops = stop_words(self.name);
        let stemmer = self.algorithm.map(Stemmer::create);
        let text = text.split('\0').next().unwrap_or_default();
        text.split(move |c| self.delimiter(c, version))
            .filter_map(move |raw| {
                if raw.is_empty() {
                    return None;
                }
                let word: String = raw.chars().map(|c| self.fold(c, version)).collect();
                if stops.contains(word.as_str()) {
                    return None;
                }
                let word = if case_sensitive { raw } else { &word };
                let stem = match &stemmer {
                    Some(stemmer) => stemmer.stem(word),
                    None => std::borrow::Cow::Borrowed(word),
                };
                let result = if version >= 3 && !diacritic_sensitive && !stem.is_ascii() {
                    stem.chars().filter_map(strip).collect()
                } else {
                    stem.into_owned()
                };
                (!result.is_empty()).then_some(result)
            })
    }
}
