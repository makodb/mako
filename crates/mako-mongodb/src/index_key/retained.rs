//! Prepared indexes admit unchanged typed keys even while old duplicates remain.
use super::*;
use std::collections::BTreeMap;

pub(super) fn normalized_nan(value: &Bson) -> Bson {
    match value {
        Bson::Double(number) if number.is_nan() => Bson::Double(f64::NAN),
        Bson::Decimal128(number) if number.to_string().contains("NaN") => {
            Bson::Decimal128("NaN".parse().expect("constant decimal NaN"))
        }
        Bson::Array(values) => Bson::Array(values.iter().map(normalized_nan).collect()),
        Bson::Document(document) => Bson::Document(
            document
                .iter()
                .map(|(field, value)| (field.clone(), normalized_nan(value)))
                .collect(),
        ),
        Bson::JavaScriptCodeWithScope(code) => {
            Bson::JavaScriptCodeWithScope(bson::JavaScriptCodeWithScope {
                code: code.code.clone(),
                scope: code
                    .scope
                    .iter()
                    .map(|(field, value)| (field.clone(), normalized_nan(value)))
                    .collect(),
            })
        }
        _ => value.clone(),
    }
}

impl Pattern {
    fn typed_keys(&self, document: &Document) -> Result<BTreeMap<Vec<u8>, Vec<u8>>> {
        let _scope = self.ordering.enter();
        let mut result = BTreeMap::new();
        self.visit(
            document,
            &mut self.empty_paths(),
            &mut Default::default(),
            &mut |key, cursors| {
                if let std::collections::btree_map::Entry::Vacant(entry) = result.entry(key) {
                    let values: Vec<Bson> = cursors
                        .iter()
                        .enumerate()
                        .map(|(field, cursor)| {
                            let Cursor::Value(value) = cursor else {
                                unreachable!("complete index tuple")
                            };
                            let component = self.component(field, value.unwrap_or(&Bson::Null))?;
                            Ok(normalized_nan(&component))
                        })
                        .collect::<Result<_>>()?;
                    entry.insert(crate::codec::encode(&bson::doc! {"values":values})?);
                }
                Ok(true)
            },
        )?;
        Ok(result)
    }

    pub fn retained_keys(
        &self,
        previous: &Document,
        current: &Document,
    ) -> Result<BTreeSet<Vec<u8>>> {
        let old = self.typed_keys(previous)?;
        Ok(self
            .typed_keys(current)?
            .into_iter()
            .filter_map(|(key, value)| (old.get(&key) == Some(&value)).then_some(key))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::doc;

    #[test]
    fn retained_numeric_types_match_reference_admission() {
        let pattern = Pattern::new(&doc! {"key":{"key":1}}).unwrap();
        for line in include_str!("../../tests/fixtures/index_unique_numeric.hex").lines() {
            let bytes: Vec<u8> = line
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect();
            let case = crate::codec::decode(&bytes).unwrap();
            let old = doc! {"key":case.get("old").unwrap().clone()};
            let new = doc! {"key":case.get("new").unwrap().clone()};
            let retained = pattern.retained_keys(&old, &new).unwrap();
            assert_eq!(
                !retained.is_empty(),
                case.get_bool("retain").unwrap(),
                "{case:?}"
            );
            if let Ok(expected) = case.get_document("duplicateValue") {
                let keys = pattern.keys(&new).unwrap();
                let actual = pattern
                    .document_for_key(&new, keys.first().unwrap())
                    .unwrap();
                assert_eq!(
                    crate::codec::encode(&actual).unwrap(),
                    crate::codec::encode(expected).unwrap(),
                    "duplicate diagnostic {case:?}"
                );
            }
        }
    }
}
