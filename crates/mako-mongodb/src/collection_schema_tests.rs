use super::*;
use bson::doc;
fn decode(text: &str) -> Document {
    let bytes: Vec<_> = text
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect();
    bson::from_slice(&bytes).unwrap()
}
#[test]
fn captured_schema_parser_responses() {
    let mut differences = Vec::new();
    let mut count = 0;
    for (index, line) in include_str!("../tests/fixtures/schema_keyword_parser.hex")
        .lines()
        .enumerate()
    {
        count += 1;
        let (schema, response) = line.split_once('\t').unwrap();
        let expected = decode(response);
        let actual = Schema::parse(&Bson::Document(decode(schema)), 0);
        let mismatch = match actual {
            Ok(_) => expected.get_f64("ok") != Ok(1.0),
            Err(error) => {
                expected.get_i32("code") != Ok(error.code)
                    || expected.get_str("errmsg").ok().map(str::as_bytes)
                        != Some(error.message.as_slice())
            }
        };
        if mismatch {
            differences.push(index);
        }
    }
    assert_eq!(count, 465);
    assert!(
        differences.is_empty(),
        "parser differences: {differences:?}"
    );
}
#[test]
fn captured_schema_failure_details() {
    let mut differences = Vec::new();
    let mut first = Vec::new();
    let mut count = 0;
    for (index, line) in include_str!("../tests/fixtures/schema_keyword_values.hex")
        .lines()
        .enumerate()
    {
        count += 1;
        let values: Vec<_> = line.split('\t').collect();
        let schema = Schema::parse(&Bson::Document(decode(values[0])), 0).unwrap();
        let failures = schema.failures(&Bson::Document(decode(values[1]))).unwrap();
        let expected = decode(values[2]);
        let errors = expected.get_array("writeErrors").ok();
        let expected = errors.map(|errors| {
            errors[0]
                .as_document()
                .unwrap()
                .get_document("errInfo")
                .unwrap()
                .get_document("details")
                .unwrap()
                .clone()
        });
        let actual = if failures.is_empty() {
            None
        } else {
            let mut details = doc! {"operatorName":"$jsonSchema"};
            schema.annotate(&mut details);
            details.insert("schemaRulesNotSatisfied", failures);
            Some(details)
        };
        if actual.as_ref().map(|v| bson::to_vec(v).unwrap())
            != expected.as_ref().map(|v| bson::to_vec(v).unwrap())
        {
            differences.push(index);
            if first.len() < 3 {
                first.push((index, actual, expected));
            }
        }
    }
    assert_eq!(count, 2200);
    assert!(
        differences.is_empty(),
        "{} schema differences: {differences:?}; first: {first:?}",
        differences.len()
    );
}

#[test]
fn captured_schema_edge_responses() {
    let mut differences = Vec::new();
    let mut samples = Vec::new();
    let mut count = 0;
    for (index, line) in include_str!("../tests/fixtures/schema_keyword_edges.hex")
        .lines()
        .enumerate()
    {
        count += 1;
        let values: Vec<_> = line.split('\t').collect();
        let schema = decode(values[0]);
        let document = decode(values[1]);
        let create = decode(values[2]);
        let validator = crate::collection_validator::Validator::parse(
            &doc! {"$jsonSchema":schema},
            &crate::expression::Context::default(),
        );
        if create.get_f64("ok") == Ok(0.0) {
            let matched = validator.is_err_and(|error| {
                create.get_i32("code") == Ok(error.code)
                    && create.get_str("errmsg").ok().map(str::as_bytes)
                        == Some(error.message.as_slice())
            });
            if !matched {
                differences.push(index);
            }
            continue;
        }
        let actual = match validator {
            Ok(validator) => match validator.check(&document) {
                Ok(()) => Bson::Null,
                Err(error) => error
                    .response()
                    .get("errInfo")
                    .cloned()
                    .unwrap_or_else(|| Bson::Document(error.response())),
            },
            Err(error) => Bson::Document(error.response()),
        };
        let response = decode(values[3]);
        let expected = response
            .get_array("writeErrors")
            .ok()
            .map(|errors| {
                errors[0]
                    .as_document()
                    .unwrap()
                    .get("errInfo")
                    .unwrap()
                    .clone()
            })
            .unwrap_or(Bson::Null);
        if bson::to_vec(&doc! {"value":&actual}).unwrap()
            != bson::to_vec(&doc! {"value":&expected}).unwrap()
        {
            differences.push(index);
            if samples.len() < 2 {
                samples.push((index, actual, expected));
            }
        }
    }
    assert_eq!(count, 1292);
    assert!(
        differences.is_empty(),
        "{} edge differences: {differences:?}; first: {samples:?}",
        differences.len()
    );
}

#[test]
fn captured_schema_parser_precedence() {
    let mut differences = Vec::new();
    let mut count = 0;
    for (index, line) in include_str!("../tests/fixtures/schema_precedence.hex")
        .lines()
        .enumerate()
    {
        count += 1;
        let (schema, response) = line.split_once('\t').unwrap();
        let expected = decode(response);
        let actual = Schema::parse(&Bson::Document(decode(schema)), 0);
        let matched = match actual {
            Ok(_) => expected.get_f64("ok") == Ok(1.0),
            Err(error) => {
                expected.get_i32("code") == Ok(error.code)
                    && expected.get_str("codeName") == Ok(error.name)
                    && expected.get_str("errmsg").ok().map(str::as_bytes)
                        == Some(error.message.as_slice())
            }
        };
        if !matched {
            differences.push(index);
        }
    }
    assert_eq!(count, 5040);
    assert!(
        differences.is_empty(),
        "precedence differences: {differences:?}"
    );
}

#[test]
fn captured_schema_semantic_precedence() {
    let mut differences = Vec::new();
    let mut count = 0;
    for (index, line) in include_str!("../tests/fixtures/schema_semantic_precedence.hex")
        .lines()
        .enumerate()
    {
        count += 1;
        let (schema, response) = line.split_once('\t').unwrap();
        let expected = decode(response);
        let actual = Schema::parse(&Bson::Document(decode(schema)), 0);
        let matched = match actual {
            Ok(_) => expected.get_f64("ok") == Ok(1.0),
            Err(error) => {
                expected.get_i32("code") == Ok(error.code)
                    && expected.get_str("codeName") == Ok(error.name)
                    && expected.get_str("errmsg").ok().map(str::as_bytes)
                        == Some(error.message.as_slice())
            }
        };
        if !matched {
            differences.push(index);
        }
    }
    assert_eq!(count, 1360);
    assert!(
        differences.is_empty(),
        "semantic precedence differences: {differences:?}"
    );
}

#[test]
fn captured_schema_duplicate_keywords() {
    let mut differences = Vec::new();
    let mut count = 0;
    for (index, line) in include_str!("../tests/fixtures/schema_duplicates.hex")
        .lines()
        .enumerate()
    {
        count += 1;
        let (schema, response) = line.split_once('\t').unwrap();
        let expected = decode(response);
        let raw: Vec<u8> = schema
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        let actual = Schema::parse(&Bson::Document(crate::codec::decode(&raw).unwrap()), 0);
        let matched = match actual {
            Ok(_) => expected.get_f64("ok") == Ok(1.0),
            Err(error) => {
                expected.get_i32("code") == Ok(error.code)
                    && expected.get_str("codeName") == Ok(error.name)
                    && expected.get_str("errmsg").ok().map(str::as_bytes)
                        == Some(error.message.as_slice())
            }
        };
        if !matched {
            differences.push(index);
        }
    }
    assert_eq!(count, 1260);
    assert!(
        differences.is_empty(),
        "duplicate keyword differences: {differences:?}"
    );
}
