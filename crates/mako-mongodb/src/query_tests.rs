use super::*;
use bson::{
    doc, spec::BinarySubtype, Binary, Decimal128, JavaScriptCodeWithScope, Regex as BsonRegex,
};

#[test]
fn canonical_points_prune_empty_membership_without_folding_expressions_or_ranges() {
    for document in [
        doc! {"$or":[{"_id":1}]},
        doc! {"_id":{"$in":[1]}},
        doc! {"$or":[{"a":{"$in":[]}},{"_id":1}]},
        doc! {"$or":[{"$and":[{"$expr":false},{"_id":{"$in":[]}}]},{"_id":1}]},
    ] {
        let mut query = Query::parse(&document).unwrap();
        query.optimize().unwrap();
        let before = query.explain_document().unwrap();
        assert_eq!(query.canonical_point_id(), Some(&Bson::Int32(1)));
        assert_eq!(query.explain_document().unwrap(), before);
    }
    for document in [
        doc! {"$or":[{"$expr":false},{"_id":1}]},
        doc! {"$or":[{"_id":{"$gt":3,"$lt":1}},{"_id":1}]},
        doc! {"_id":{"$gte":1,"$lte":1}},
        doc! {"$or":[{"_id":1},{"_id":2}]},
        doc! {"$or":[{"_id":{"$in":[]}},{"a":1}]},
        doc! {"$or":[{"_id":{"$in":[]}},{"_id":null}]},
    ] {
        let mut query = Query::parse(&document).unwrap();
        query.optimize().unwrap();
        assert!(query.canonical_point_id().is_none());
    }
}

#[test]
fn bson_and_shared_inputs_agree_on_predicates_paths_and_runtime_errors() {
    let mut values = vec![
        Bson::Null,
        Bson::Undefined,
        Bson::Boolean(false),
        Bson::Boolean(true),
        Bson::Int32(1),
        Bson::Int64(1),
        Bson::Int64(9_007_199_254_740_993),
        Bson::Double(9_007_199_254_740_992.0),
        Bson::Double(f64::NAN),
        Bson::Double(f64::INFINITY),
        Bson::Double(-0.0),
        Bson::Decimal128("1.00".parse::<Decimal128>().unwrap()),
        Bson::Decimal128("NaN".parse::<Decimal128>().unwrap()),
        Bson::Decimal128("1E-6176".parse::<Decimal128>().unwrap()),
        Bson::String("x".into()),
        Bson::String("".into()),
        Bson::Symbol("x".into()),
        Bson::Binary(Binary {
            subtype: BinarySubtype::Generic,
            bytes: vec![5],
        }),
        Bson::Binary(Binary {
            subtype: BinarySubtype::BinaryOld,
            bytes: vec![5],
        }),
        Bson::ObjectId(bson::oid::ObjectId::from_bytes([0; 12])),
        Bson::DateTime(bson::DateTime::from_millis(0)),
        Bson::Timestamp(bson::Timestamp {
            time: 1,
            increment: 2,
        }),
        Bson::RegularExpression(BsonRegex {
            pattern: "x".into(),
            options: "mi".into(),
        }),
        Bson::JavaScriptCode("x".into()),
        Bson::JavaScriptCodeWithScope(JavaScriptCodeWithScope {
            code: "x".into(),
            scope: doc! { "a": 1 },
        }),
        Bson::MinKey,
        Bson::MaxKey,
        Bson::Document(doc! {}),
        Bson::Document(doc! { "b": 1, "a": 2 }),
        Bson::Document(doc! { "a": 2, "b": 1 }),
        Bson::Document(doc! { "0": 7, "b": [1, null] }),
        Bson::Array(vec![]),
        Bson::Array(vec![Bson::Int32(1)]),
        Bson::Array(vec![Bson::Document(doc! { "0": 7 }), Bson::Int32(8)]),
        Bson::Array(vec![Bson::Array(vec![Bson::Int32(1)])]),
        Bson::Array(vec![Bson::Array(vec![Bson::Document(doc! { "b": 1 })])]),
    ];
    let mut pointer = vec![0; 4];
    pointer.extend(b"\x0ca\0\x03\0\0\0ns\0");
    pointer.extend([0; 12]);
    pointer.push(0);
    let length = pointer.len() as i32;
    pointer[..4].copy_from_slice(&length.to_le_bytes());
    values.push(crate::codec::decode(&pointer).unwrap().remove("a").unwrap());
    let mut rows = vec![doc! {}];
    for value in &values {
        rows.push(doc! { "a": value.clone() });
        rows.push(doc! { "a": [value.clone(), null] });
    }
    let mut queries = vec![doc! {}];
    for path in ["a", "a.b", "a.0", "a.0.b", "a.0.0", "a.00", "a.b.c"] {
        for operand in [
            Bson::Null,
            Bson::Int32(1),
            Bson::Int32(7),
            Bson::Array(vec![]),
            Bson::Array(vec![Bson::Int32(1)]),
        ] {
            for operator in ["$eq", "$ne", "$gt", "$lte", "$in", "$nin"] {
                let value = if matches!(operator, "$in" | "$nin") {
                    Bson::Array(vec![operand.clone()])
                } else {
                    operand.clone()
                };
                queries.push(doc! { path: { operator: value } });
            }
        }
        for condition in [
            doc! { "$exists": true },
            doc! { "$exists": false },
            doc! { "$size": 0 },
            doc! { "$size": 2 },
            doc! { "$mod": [2, 1] },
            doc! { "$bitsAllSet": [0, 63] },
            doc! { "$bitsAnySet": [0, 64] },
            doc! { "$bitsAllClear": [1] },
            doc! { "$bitsAnyClear": [0, 1] },
            doc! { "$regex": "x", "$options": "i" },
        ] {
            queries.push(doc! { path: condition });
        }
        for code in (-1..=19).filter(|code| *code != 0).chain([127]) {
            queries.push(doc! { path: { "$type": code } });
        }
    }
    for operand in &values {
        for operator in ["$eq", "$lt", "$lte", "$gt", "$gte", "$ne"] {
            if matches!(operand, Bson::RegularExpression(_)) && operator != "$eq" {
                continue;
            }
            queries.push(doc! { "a": { operator: operand.clone() } });
        }
    }
    for condition in [
        doc! { "$eq": 1 },
        doc! { "$type": "number" },
        doc! { "$mod": [2, 1] },
        doc! { "$not": { "$eq": 1 } },
        doc! { "0": 1 },
        doc! { "b": null },
        doc! {},
    ] {
        queries.push(doc! { "a": { "$elemMatch": condition.clone() } });
        queries.push(doc! { "a": { "$all": [{ "$elemMatch": condition }] } });
    }
    queries.extend([
        doc! { "$and": [{ "a": { "$ne": null } }, { "a.b": { "$exists": true } }] },
        doc! { "$or": [{ "a": null }, { "a.0": 1 }] },
        doc! { "$nor": [{ "a": { "$type": "number" } }, { "a.b": 1 }] },
        doc! { "$expr": { "$eq": ["$a", "$a"] } },
        doc! { "$expr": { "$size": "$a" } },
        doc! { "$expr": { "$in": [1, "$a"] } },
        doc! { "$and": [{ "a": { "$type": "array" } }, { "$expr": { "$size": "$a" } }] },
    ]);
    let shared = rows
        .iter()
        .cloned()
        .map(Value::from_document)
        .collect::<Result<Vec<_>>>()
        .unwrap();
    for document in queries {
        let query = Query::parse(&document).unwrap();
        for (row, value) in rows.iter().zip(&shared) {
            assert_eq!(
                query.matches(row).map_err(|error| error.code),
                query.matches(value).map_err(|error| error.code),
                "query {document:?}, row {row:?}"
            );
        }
    }
}

#[test]
fn shared_predicates_and_indexed_element_matches_do_not_expand_large_values() {
    let mut large = Value::from_bson(Bson::Int64(7)).unwrap();
    for _ in 0..80 {
        large = Value::object(vec![("a".into(), large.clone()), ("b".into(), large)]);
    }
    assert_eq!(large.bytes(), usize::MAX);
    let input = Value::object(vec![
        ("needle".into(), large.clone()),
        ("rows".into(), Value::array(vec![Value::array(vec![large])])),
    ]);
    for (query, expected) in [
        (doc! { "needle": { "$gt": {} } }, true),
        (doc! { "needle": { "$eq": {} } }, false),
        (doc! { "needle": { "$lt": null } }, false),
        (doc! { "needle.a": { "$exists": true } }, true),
        (doc! { "rows": { "$size": 1 } }, true),
        (doc! { "rows.0.0": { "$type": "object" } }, true),
        (
            doc! { "rows": { "$elemMatch": { "0": { "$type": "object" } } } },
            true,
        ),
        (
            doc! { "rows": { "$elemMatch": { "00": { "$exists": true } } } },
            false,
        ),
        (doc! { "$expr": { "$eq": ["$needle", "$needle"] } }, true),
    ] {
        assert_eq!(
            Query::parse(&query).unwrap().matches(&input).unwrap(),
            expected,
            "{query:?}"
        );
    }
}
