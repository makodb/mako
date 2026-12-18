//! Select rows without replacement by retaining the largest independent
//! random keys. The blocking sorter handles memory budgets and spill runs.
use super::{sorting::Sorting, Bson, Error, Result, Value};

pub(super) fn parse(operand: &Bson, allow_disk: bool) -> Result<Sorting> {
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
        let number = crate::key::numeric_i64(value)?.ok_or_else(|| {
            Error::new(
                28746,
                "Location28746",
                "size argument to $sample must be a number",
            )
        })?;
        size = Some(u64::try_from(number).map_err(|_| {
            Error::new(
                28747,
                "Location28747",
                "size argument to $sample must not be negative",
            )
        })?);
    }
    let size = size
        .ok_or_else(|| Error::new(28749, "Location28749", "$sample stage must specify a size"))?;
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
