use super::*;

fn bytes(hex: &str) -> Vec<u8> {
    hex.as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn compare(fixture: &str, count: usize, raw: bool) {
    assert_eq!(fixture.lines().count(), count);
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let mut context = Context::new(Engine::new(store)).unwrap();
    let mut differences = Vec::new();
    for (index, row) in fixture.lines().enumerate() {
        let (command, reply) = row.split_once('\t').unwrap();
        let encoded = bytes(command);
        let command = crate::codec::decode(&encoded).unwrap();
        let expected = crate::codec::decode(&bytes(reply)).unwrap();
        let actual =
            context.execute_with_raw(&command, raw.then_some(encoded.as_slice()), false, 1);
        if actual != expected {
            differences.push((index, command, actual, expected));
        }
    }
    assert!(
        differences.is_empty(),
        "{} mismatches: {:?}",
        differences.len(),
        &differences[..differences.len().min(16)]
    );
}

#[test]
fn collection_read_preferences_match_reference_bson() {
    compare(
        include_str!("../tests/fixtures/read_preference.tsv"),
        2546,
        false,
    );
}

#[test]
fn ordered_read_preferences_match_reference_bson() {
    compare(
        include_str!("../tests/fixtures/read_preference_raw.tsv"),
        307,
        true,
    );
}
