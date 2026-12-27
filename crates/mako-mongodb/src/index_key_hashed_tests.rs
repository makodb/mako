use super::*;

fn decode(text: &str) -> Document {
    let bytes: Vec<_> = text
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect();
    crate::codec::decode(&bytes).unwrap()
}

#[test]
fn hashed_keys_and_array_errors_match_reference() {
    let mut count = 0;
    for line in include_str!("../tests/fixtures/index_hashed_keys.tsv").lines() {
        let (label, text) = line.split_once('\t').unwrap();
        let case = decode(text);
        let spec = case.get_document("spec").unwrap();
        let document = case.get_document("document").unwrap();
        let pattern = Pattern::new(spec).unwrap();
        let actual = pattern.keys_with_paths(document);
        if let Ok(expected) = case.get_document("error") {
            let error = actual.err().unwrap();
            assert_eq!(error.code, expected.get_i32("code").unwrap(), "{label}");
            assert_eq!(
                error.message,
                expected.get_str("errmsg").unwrap().as_bytes(),
                "{label}"
            );
        } else {
            let actual = actual.unwrap_or_else(|error| panic!("{label}: {error}"));
            assert!(actual.multikey.iter().all(BTreeSet::is_empty), "{label}");
            assert_eq!(
                actual.values.len(),
                case.get_i32("count").unwrap() as usize,
                "{label}"
            );
            if let Ok(tuple) = case.get_document("tuple") {
                let mut expected = Vec::new();
                for ((_, value), (_, descending)) in tuple.iter().zip(&pattern.fields) {
                    let mut component = crate::ordered_key::encode(value).unwrap();
                    if *descending {
                        for byte in &mut component {
                            *byte = !*byte;
                        }
                    }
                    expected.extend(component);
                }
                assert_eq!(actual.values, BTreeSet::from([expected.clone()]), "{label}");
                assert_eq!(
                    pattern.document_for_key(document, &expected).unwrap(),
                    *tuple,
                    "{label}"
                );
            }
        }
        count += 1;
    }
    assert_eq!(count, 240);
}

#[test]
fn stored_hashes_match_prepared_unique_reference_collisions() {
    let pattern = Pattern::new(&bson::doc! {"key": {"k": "hashed"}, "name": "candidate"}).unwrap();
    let mut count = 0;
    for line in include_str!("../tests/fixtures/index_hashed_stored_values.tsv").lines() {
        let (label, text) = line.split_once('\t').unwrap();
        let case = decode(text);
        let document = case.get_document("value").unwrap();
        let actual = pattern.keys_with_paths(document);
        if let Ok(expected) = case.get_document("error") {
            let error = actual.err().unwrap();
            assert_eq!(error.code, expected.get_i32("code").unwrap(), "{label}");
            assert_eq!(
                error.message,
                expected.get_str("errmsg").unwrap().as_bytes(),
                "{label}"
            );
        } else {
            let actual = actual.unwrap_or_else(|error| panic!("{label}: {error}"));
            let hash = case.get("hash").unwrap();
            let encoded = crate::ordered_key::encode(hash).unwrap();
            assert_eq!(actual.values, BTreeSet::from([encoded.clone()]), "{label}");
            assert_eq!(
                pattern.document_for_key(document, &encoded).unwrap(),
                bson::doc! {"k": hash.clone()},
                "{label}"
            );
        }
        count += 1;
    }
    assert_eq!(count, 944);
}
