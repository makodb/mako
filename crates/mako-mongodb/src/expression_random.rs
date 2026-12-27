//! Per-evaluation random doubles. Random expressions never become constants.
use super::Expression;
use crate::{
    error::{Error, Result},
    expression_value::Value,
};
use bson::Bson;

pub(super) fn parse(value: &Bson) -> Result<Expression> {
    let empty = match value {
        Bson::Document(fields) => fields.is_empty(),
        Bson::Array(values) => values.is_empty(),
        _ => {
            return Err(Error::new(
                10065,
                "Location10065",
                "invalid parameter: expected an object ($rand)",
            ))
        }
    };
    if !empty {
        return Err(Error::new(
            3040501,
            "Location3040501",
            "$rand does not currently accept arguments",
        ));
    }
    Ok(Expression::Random)
}

pub(super) fn evaluate() -> Result<Value> {
    Value::from_bson(Bson::Double(rand::random::<f64>()))
}

pub(super) fn metadata(
    value: &Bson,
    strict: bool,
    proximity: bool,
    text_score: bool,
    fusion: Option<bool>,
) -> Result<Expression> {
    let name = value.as_string_bytes().ok_or_else(|| {
        Error::new(
            17307,
            "Location17307",
            "$meta only supports string arguments",
        )
    })?;
    match name {
        b"randVal" => Ok(Expression::RandVal),
        b"textScore" | b"indexKey" | b"searchScore" | b"searchHighlights" if strict => {
            Err(Error::new(
                323,
                "APIStrictError",
                format!(
                    "Provided apiStrict is true with an unstable meta field \"{}\"",
                    String::from_utf8_lossy(name)
                ),
            ))
        }
        b"textScore" if text_score => Ok(Expression::TextScore),
        b"textScore" => Err(Error::new(
            40218,
            "Location40218",
            "query requires text score metadata, but it is not available",
        )),
        b"geoNearDistance" if proximity => Ok(Expression::GeoDistance),
        b"geoNearPoint" if proximity => Ok(Expression::GeoPoint),
        b"geoNearPoint" => Err(Error::new(
            40218,
            "Location40218",
            "query requires $geoNear point metadata, but it is not available",
        )),
        b"geoNearDistance" => Err(Error::new(
            40218,
            "Location40218",
            "query requires $geoNear distance metadata, but it is not available",
        )),
        b"recordId" => Ok(Expression::RecordId),
        b"indexKey" => Ok(Expression::IndexKey),
        b"sortKey" => Ok(Expression::SortKey),
        b"score" if fusion.is_some() => Ok(Expression::FusionScore),
        b"scoreDetails" if fusion == Some(true) => Ok(Expression::FusionDetails),
        b"searchScore"
        | b"searchHighlights"
        | b"searchScoreDetails"
        | b"searchSequenceToken"
        | b"vectorSearchScore"
        | b"score"
        | b"scoreDetails"
        | b"stream" => Err(Error::unsupported("requested metadata is not implemented")),
        _ => Err(Error::from_bytes(
            17308,
            "Location17308",
            [b"Unsupported $meta field: ".as_slice(), name].concat(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expression::Context;
    use bson::doc;

    #[test]
    fn random_samples_survive_optimization_and_cloning() {
        let root = Value::object(Vec::new());
        for argument in [Bson::Document(doc! {}), Bson::Array(Vec::new())] {
            let expression = Expression::parse(
                &Bson::Document(doc! {"$rand": argument}),
                &Context::default(),
            )
            .unwrap()
            .optimize()
            .unwrap();
            assert!(!expression.is_constant());
            assert_eq!(
                expression
                    .serialize_for_plan()
                    .unwrap()
                    .materialize(1024)
                    .unwrap(),
                Bson::Document(doc! {"$rand": {}})
            );
            let mut samples = std::collections::HashSet::new();
            for _ in 0..32 {
                let value = expression
                    .clone()
                    .evaluate(&root, None)
                    .unwrap()
                    .unwrap()
                    .materialize(1024)
                    .unwrap();
                let Bson::Double(sample) = value else {
                    panic!("sample must be a double")
                };
                assert!((0.0..1.0).contains(&sample));
                samples.insert(sample.to_bits());
            }
            assert!(samples.len() > 1);
        }
    }

    #[test]
    fn dead_random_branch_keeps_classic_group_execution() {
        let expression = Expression::parse(
            &Bson::Document(doc! {"$cond": [true, 42, {"$rand": {}}]}),
            &Context::default(),
        )
        .unwrap();
        let mut classic = false;
        let optimized = expression.optimize_for_group(&mut classic).unwrap();
        assert!(classic);
        assert_eq!(
            optimized
                .evaluate(&Value::object(Vec::new()), None)
                .unwrap()
                .unwrap()
                .materialize(1024)
                .unwrap(),
            Bson::Int32(42)
        );
    }
}
