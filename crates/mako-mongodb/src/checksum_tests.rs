//! Replay the legacy checksum command captures on both storage backends.
use crate::document::{Context, Engine};
use crate::storage::Store;
use bson::Bson;
use std::sync::Arc;

const GRID_FS: &str = include_str!("../tests/fixtures/filemd5.hex");
const DATABASE: &str = include_str!("../tests/fixtures/database_hash.hex");

fn replay(store: Arc<Store>, cases: &str, count: usize) {
    let mut context = Context::new(Engine::new(store)).unwrap();
    let mut differences = Vec::new();
    for (index, line) in cases.lines().enumerate() {
        let bytes = line
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect::<Vec<_>>();
        let case = crate::codec::decode(&bytes).unwrap();
        for command in case.get_array("setup").unwrap() {
            let reply = context.execute(command.as_document().unwrap(), 1);
            assert!(
                reply.get_f64("ok") == Ok(1.0) && !reply.contains_key("writeErrors"),
                "{reply:?}"
            );
        }
        let command = case.get_document("command").unwrap();
        let expected = case.get_document("expected").unwrap();
        let mut actual = context.execute(command, 1);
        if actual.contains_key("collections") {
            assert!(actual.get_i32("timeMillis").unwrap() >= 0);
            actual.insert("host", "<host>");
            actual.insert("timeMillis", 0);
            let mut names = bson::Document::new();
            for (name, uuid) in actual.get_document("uuids").unwrap() {
                assert!(
                    matches!(uuid, Bson::Binary(b) if b.subtype == bson::spec::BinarySubtype::Uuid && b.bytes.len() == 16)
                );
                names.insert(name.clone(), true);
            }
            actual.insert("uuids", names);
        }
        if crate::codec::encode(&actual).unwrap() != crate::codec::encode(expected).unwrap() {
            differences.push(format!(
                "{index} {command:?} got {actual:?} expected {expected:?}"
            ));
        }
    }
    assert_eq!(cases.lines().count(), count);
    assert!(
        differences.is_empty(),
        "{} differences\n{}",
        differences.len(),
        differences.join("\n")
    );
}

#[test]
fn filemd5_reference_in_memory() {
    replay(Store::in_memory().unwrap(), GRID_FS, 58);
}

#[test]
fn filemd5_reference_on_mako() {
    let directory = tempfile::tempdir().unwrap();
    replay(Store::open(directory.path()).unwrap(), GRID_FS, 58);
}

#[test]
fn database_hash_reference_in_memory() {
    replay(Store::in_memory().unwrap(), DATABASE, 116);
}

#[test]
fn database_hash_reference_on_mako() {
    let directory = tempfile::tempdir().unwrap();
    replay(Store::open(directory.path()).unwrap(), DATABASE, 116);
}
