use crate::{
    codec,
    expression::{Context, Expression},
    expression_value::{storage, Value},
    query::Query,
};
use bson::{doc, Bson, Document, FieldName};

fn names() -> [FieldName; 3] {
    [vec![0xff].into(), vec![0x80].into(), "\u{fffd}".into()]
}

fn document() -> Document {
    names()
        .into_iter()
        .enumerate()
        .map(|(i, name)| (name, Bson::Int32(i as i32)))
        .collect()
}

#[test]
fn distinct_raw_names_survive_server_codec_and_spill_but_strict_client_codec_rejects_them() {
    let document = document();
    let bytes = codec::encode(&document).unwrap();
    let decoded = codec::decode(&bytes).unwrap();
    assert_eq!(decoded, document);
    assert_eq!(codec::encode(&decoded).unwrap(), bytes);
    assert!(bson::to_vec(&document).is_err());
    assert!(bson::from_slice::<Document>(&bytes).is_err());
    let value = Value::from_document(document.clone()).unwrap();
    value.enable_cursor_cache();
    for name in names() {
        value.cache_field(&name);
    }
    let restored = storage::decode(&storage::serialize(&value).unwrap()).unwrap();
    assert_eq!(
        restored.materialize(1024).unwrap(),
        Bson::Document(document)
    );
    assert_eq!(restored.cursor_bytes(), value.cursor_bytes());
}

#[test]
fn query_paths_expression_references_and_projection_keep_raw_names_distinct() {
    let document = document();
    let root = Value::from_document(document.clone()).unwrap();
    for (i, name) in names().iter().enumerate() {
        for candidate in 0..3 {
            let query = Query::parse(&doc! { name.clone(): candidate }).unwrap();
            assert_eq!(query.matches(&document).unwrap(), i == candidate as usize);
            assert_eq!(query.matches(&root).unwrap(), i == candidate as usize);
        }
        let reference = Bson::from_string_bytes([b"$".as_slice(), name.as_bytes()].concat());
        let expression = Expression::parse(&reference, &Context::default()).unwrap();
        assert_eq!(
            expression.evaluate(&root, None).unwrap().unwrap().scalar(),
            Some(&Bson::Int32(i as i32))
        );
        assert_eq!(
            expression.serialize_for_plan().unwrap().scalar(),
            Some(&reference)
        );
        let projection =
            crate::projection::Projection::parse(&doc! { name.clone(): 1, "_id": 0 }).unwrap();
        let projected = projection
            .apply(document.clone(), &Query::parse(&doc! {}).unwrap())
            .unwrap();
        assert_eq!(projected, doc! { name.clone(): i as i32 });
    }
}

#[test]
fn literal_field_mutation_and_secondary_keys_address_original_bytes() {
    let document = document();
    let root = Value::from_document(document.clone()).unwrap();
    let mut keys = std::collections::BTreeSet::new();
    for (i, name) in names().iter().enumerate() {
        let mutation = Expression::parse(
            &doc! { "$setField": {
                "field": {"$literal": Bson::from(name.clone())}, "input": "$$ROOT", "value": 99
            }}
            .into(),
            &Context::default(),
        )
        .unwrap();
        let result = mutation.evaluate(&root, None).unwrap().unwrap();
        for (j, other) in names().iter().enumerate() {
            assert_eq!(
                result.get(other).unwrap().scalar(),
                Some(&Bson::Int32(if i == j { 99 } else { j as i32 }))
            );
        }
        let pattern = crate::index_key::Pattern::new(&doc! {"key": {name.clone(): 1}}).unwrap();
        let key = pattern.keys(&document).unwrap();
        assert_eq!(key.len(), 1);
        assert!(keys.insert(key));
    }
}
