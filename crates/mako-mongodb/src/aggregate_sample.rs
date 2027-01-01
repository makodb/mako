//! Select rows without replacement by retaining the largest independent
//! random keys. The blocking sorter handles memory budgets and spill runs.
use super::{sorting::Sorting, Bson, Document, Error, Result, Value};
use crate::key::{compare_numbers, numeric_integer};
use bson::doc;
use std::borrow::Cow;

/// Lower a top-level $match sample rate to the per-document expression
/// specified by the manual. Preserve every other condition, including $expr.
pub(super) fn match_filter(filter: &Document) -> Result<Cow<'_, Document>> {
    let Some(rate) = filter.get("$sampleRate") else {
        return Ok(Cow::Borrowed(filter));
    };
    if !matches!(
        rate,
        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
    ) || crate::compare::is_nan(rate)
        || compare_numbers(rate, &Bson::Int32(0))?.is_lt()
        || compare_numbers(rate, &Bson::Int32(1))?.is_gt()
    {
        return Err(Error::bad_value(
            "$sampleRate must be a number between 0 and 1",
        ));
    }
    let selection = doc! {"$expr": {"$lt": [{"$rand": {}}, rate.clone()]}};
    if filter.len() == 1 {
        return Ok(Cow::Owned(selection));
    }
    let mut rest = filter.clone();
    rest.remove("$sampleRate");
    Ok(Cow::Owned(doc! {"$and": [rest, selection]}))
}

/// An empty draw has no random keys and needs no sorter. Only recognize a
/// complete specification here so other fields still go through validation.
pub(super) fn parse_stage(operand: &Bson, allow_disk: bool) -> Result<Option<Box<Sorting>>> {
    if let Some(size) = operand
        .as_document()
        .filter(|spec| spec.len() == 1)
        .and_then(|spec| spec.get("size"))
    {
        if numeric_integer(size)? == Some(0) {
            return Ok(None);
        }
    }
    parse(operand, allow_disk).map(|sort| Some(Box::new(sort)))
}

// The random-key sorter only handles positive draws.
fn parse(operand: &Bson, allow_disk: bool) -> Result<Sorting> {
    let spec = operand.as_document().ok_or_else(|| {
        Error::new(
            28745,
            "Location28745",
            "the $sample stage specification must be an object",
        )
    })?;
    let mut size = None;
    for (name, value) in spec {
        if name != "size" {
            let mut message = b"unrecognized option to $sample: ".to_vec();
            message.extend_from_slice(name.as_bytes());
            return Err(Error::from_bytes(28748, "Location28748", message));
        }
        let number = numeric_integer(value)?.ok_or_else(|| {
            Error::new(
                28746,
                "Location28746",
                if matches!(value, Bson::Double(_) | Bson::Decimal128(_)) {
                    "size argument to $sample must be an integer"
                } else {
                    "size argument to $sample must be a number"
                },
            )
        })?;
        if number < 0 {
            return Err(Error::new(
                28747,
                "Location28747",
                "size argument to $sample must not be negative",
            ));
        }
        size = Some(number as u64);
    }
    let size = size
        .ok_or_else(|| Error::new(28749, "Location28749", "$sample stage must specify a size"))?;
    if size == 0 {
        return Err(Error::bad_value("a sample sorter requires a positive size"));
    }
    // Keys are supplied directly. The sort direction never reads a user field.
    let mut sorter = Sorting::parse(&Bson::Document(bson::doc! {"randVal": -1}), allow_disk)?;
    sorter.top = Some(size);
    Ok(sorter)
}

pub(super) fn push(sorter: &mut Sorting, row: Value) -> Result<()> {
    sorter.push_keyed(row, vec![Value::from_bson(Bson::Double(rand::random()))?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_rate_keeps_existing_expressions_and_rejects_invalid_operands() {
        let filter = doc! {"$expr": false, "tag": 2, "$sampleRate": 1.0};
        assert_eq!(
            *match_filter(&filter).unwrap(),
            doc! {"$and": [{"$expr": false, "tag": 2}, {"$expr": {"$lt": [{"$rand": {}}, 1.0]}}]}
        );
        assert!(filter.contains_key("$sampleRate"));
        for rate in [
            Bson::Double(f64::NAN),
            Bson::Double(-0.1),
            Bson::Int32(2),
            Bson::Null,
        ] {
            assert!(match_filter(&doc! {"$sampleRate": rate}).is_err());
        }
    }

    #[test]
    fn sample_requires_a_positive_integral_size() {
        for size in [0.0, -1.0, 1.5, f64::INFINITY] {
            assert!(parse(&Bson::Document(doc! {"size": size}), false).is_err());
        }
        assert_eq!(
            parse(&Bson::Document(doc! {"size": 3_i64}), false)
                .unwrap()
                .top,
            Some(3)
        );
    }

    #[test]
    fn empty_sample_skips_the_producer_and_finishes_downstream_stages() {
        use crate::aggregate::Pipeline;
        use crate::expression::Context;
        for size in [
            Bson::Int32(0),
            Bson::Int64(0),
            Bson::Double(-0.0),
            Bson::Decimal128("0.00".parse().unwrap()),
        ] {
            let stages = [
                doc! {"$sort": {"weight": 1}}.into(),
                doc! {"$sample": {"size": size}}.into(),
                doc! {"$facet": {"totals": [{"$count": "selected"}]}}.into(),
            ];
            let mut pipeline =
                Pipeline::parse_external(&stages, &Context::default(), false).unwrap();
            assert!(!pipeline.needs_input());
            let (rows, more) = pipeline
                .page_external(8, || panic!("read before empty draw"))
                .unwrap();
            assert_eq!(rows, [doc! {"totals": []}]);
            assert!(!more);
        }
        let invalid = doc! {"size": 0, "unexpected": false};
        assert_eq!(
            parse_stage(&invalid.into(), true).err().unwrap().code,
            28748
        );
    }

    #[test]
    fn sample_spilled_runs_preserve_cardinality_and_values() {
        let mut sorter = parse(&Bson::Document(bson::doc! {"size":7}), true).unwrap();
        sorter.use_shared_spill(256);
        for i in 0..64 {
            let row = Value::from_document(bson::doc! {"_id":i,"randVal":"untouched"}).unwrap();
            push(&mut sorter, row).unwrap();
        }
        sorter.finish().unwrap();
        let mut seen = std::collections::HashSet::new();
        let mut previous = 1.0;
        while let Some(row) = sorter.next_sample().unwrap() {
            let key = row.rand_val().unwrap();
            assert!((0.0..1.0).contains(&key) && key <= previous);
            previous = key;
            let Bson::Document(doc) = row.materialize(1024).unwrap() else {
                panic!()
            };
            let id = doc.get_i32("_id").unwrap();
            assert!((0..64).contains(&id) && seen.insert(id));
            assert_eq!(doc.get_str("randVal"), Ok("untouched"));
        }
        assert_eq!(seen.len(), 7);
    }
}
