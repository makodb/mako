//! Bucket validation and lowering share the group and sort executors.
use super::grouping::Grouping;
use crate::{
    command::bson_type_name,
    error::{Error, Result},
    expression::{compare_values, Context, Expression},
    expression_value::{Data, Value},
};
use bson::{doc, Bson};
use std::cmp::Ordering;

pub(super) fn parse(operand: &Bson, context: &Context, allow_disk: bool) -> Result<Grouping> {
    let fields = operand.as_document().ok_or_else(|| {
        error(
            40201,
            format!(
                "Argument to $bucket stage must be an object, but found type: {}.",
                bson_type_name(operand)
            ),
        )
    })?;
    let mut group_by = None;
    let mut boundaries = None;
    let mut default = None;
    let mut output = None;
    for (name, value) in fields {
        match name.as_str() {
            Some("groupBy") => {
                let valid = value
                    .as_string_bytes()
                    .is_some_and(|path| path.starts_with(b"$"))
                    || value.as_document().is_some_and(|object| {
                        object
                            .keys()
                            .next()
                            .is_some_and(|name| name.as_bytes().starts_with(b"$"))
                    });
                if !valid {
                    return Err(value_error(40202, "The $bucket 'groupBy' field must be defined as a $-prefixed path or an expression, but found: ", value)?);
                }
                // The generated group parses this expression after bucket options.
                group_by = Some(value.clone());
            }
            Some("boundaries") => {
                let values = value.as_array().ok_or_else(|| {
                    error(
                        40200,
                        format!(
                            "The $bucket 'boundaries' field must be an array, but found type: {}.",
                            bson_type_name(value)
                        ),
                    )
                })?;
                let mut constants = Vec::with_capacity(values.len());
                for value in values {
                    constants.push(constant(value, context, 40191, "The $bucket 'boundaries' field must be an array of constant values, but found value: ")?);
                }
                if constants.len() < 2 {
                    return Err(error(40192, format!("The $bucket 'boundaries' field must have at least 2 values, but found {} value(s).", constants.len())));
                }
                for (index, pair) in constants.windows(2).enumerate() {
                    if rank(&pair[0]) != rank(&pair[1]) {
                        return Err(error(40193, format!("All values in the the 'boundaries' option to $bucket must have the same type. Found conflicting types {} and {}.", type_name(&pair[0]), type_name(&pair[1]))));
                    }
                    if compare_values(&pair[0], &pair[1])? != Ordering::Less {
                        let mut message = format!("The 'boundaries' option to $bucket must be sorted, but elements {index} and {} are not in ascending order (", index + 1).into_bytes();
                        value_text(&mut message, &pair[0])?;
                        message.extend_from_slice(b" is not less than ");
                        value_text(&mut message, &pair[1])?;
                        message.extend_from_slice(b").");
                        return Err(Error::from_bytes(40194, "Location40194", message));
                    }
                }
                boundaries = Some(constants);
            }
            Some("default") => {
                default = Some(constant(
                    value,
                    context,
                    40195,
                    "The $bucket 'default' field must be a constant expression, but found: ",
                )?)
            }
            Some("output") => {
                output = Some(value.as_document().ok_or_else(|| error(40196, format!("The $bucket 'output' field must be an object, but found type: {}.", bson_type_name(value))))?.clone());
            }
            _ => {
                let mut message = b"Unrecognized option to $bucket: ".to_vec();
                message.extend_from_slice(name.as_bytes());
                message.push(b'.');
                return Err(Error::from_bytes(40197, "Location40197", message));
            }
        }
    }
    let (Some(group_by), Some(boundaries)) = (group_by, boundaries) else {
        return Err(error(
            40198,
            "$bucket requires 'groupBy' and 'boundaries' to be specified.",
        ));
    };
    if let Some(value) = &default {
        if compare_values(value, &boundaries[0])? != Ordering::Less
            && compare_values(value, boundaries.last().unwrap())? == Ordering::Less
        {
            return Err(error(40199, "The $bucket 'default' field must be less than the lowest boundary or greater than or equal to the highest boundary."));
        }
    }
    let branches = boundaries
        .windows(2)
        .map(|pair| {
            Ok(Bson::Document(doc! {
                "case": {"$and": [
                    {"$gte": [group_by.clone(), literal(&pair[0])?]},
                    {"$lt": [group_by.clone(), literal(&pair[1])?]},
                ]},
                "then": literal(&pair[0])?,
            }))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut switch = doc! {"branches": branches};
    if let Some(default) = default {
        switch.insert("default", literal(&default)?);
    }
    let mut group = output.unwrap_or_else(|| doc! {"count": {"$sum": 1}});
    if group.contains_key("_id") {
        return Err(Error::new(
            15948,
            "Location15948",
            "a group's _id may only be specified once",
        ));
    }
    group.insert("_id", doc! {"$switch": switch});
    Grouping::parse(&Bson::Document(group), context, allow_disk)
}

fn constant(value: &Bson, context: &Context, code: i32, prefix: &str) -> Result<Value> {
    let expression = Expression::parse(value, context)?.optimize()?;
    if !expression.is_constant() {
        return Err(value_error(code, prefix, value)?);
    }
    Ok(expression
        .evaluate(&Value::object(Vec::new()), None)?
        .unwrap_or_else(Value::missing))
}

fn literal(value: &Value) -> Result<Bson> {
    if value.is_missing() {
        return Ok(Bson::String("$$REMOVE".into()));
    }
    Ok(Bson::Document(
        doc! {"$const": value.materialize(crate::MAX_BSON_BYTES)?},
    ))
}

fn rank(value: &Value) -> i32 {
    match value.data() {
        Data::Missing => 0,
        Data::Scalar(value) => crate::compare::rank(value),
        Data::Array(_) => 25,
        Data::Object { .. } => 20,
    }
}

fn type_name(value: &Value) -> &'static str {
    match value.data() {
        Data::Missing => "missing",
        Data::Scalar(value) => bson_type_name(value),
        Data::Array(_) => "array",
        Data::Object { .. } => "object",
    }
}

fn value_text(output: &mut Vec<u8>, value: &Value) -> Result<()> {
    if value.is_missing() {
        output.extend_from_slice(b"MISSING");
        return Ok(());
    }
    boundary_text(output, &value.materialize(crate::MAX_BSON_BYTES)?)
}

fn value_error(code: i32, prefix: &str, value: &Bson) -> Result<Error> {
    let mut error = error(code, prefix);
    crate::bson_diagnostic::value(&mut error.message, value)?;
    error.message.push(b'.');
    Ok(error)
}

// Value diagnostics use compact object/array delimiters, unlike BSON element
// diagnostics used for the original, unparsed bucket operands.
fn boundary_text(output: &mut Vec<u8>, value: &Bson) -> Result<()> {
    match value {
        Bson::Array(values) => {
            output.push(b'[');
            for (index, value) in values.iter().enumerate() {
                if index != 0 {
                    output.extend_from_slice(b", ");
                }
                boundary_text(output, value)?;
            }
            output.push(b']');
        }
        Bson::Document(fields) => {
            output.push(b'{');
            for (index, (name, value)) in fields.iter().enumerate() {
                if index != 0 {
                    output.extend_from_slice(b", ");
                }
                output.extend_from_slice(name.as_bytes());
                output.extend_from_slice(b": ");
                boundary_text(output, value)?;
            }
            output.push(b'}');
        }
        Bson::Double(value) => {
            output.extend_from_slice(crate::expression::diagnostic_double(*value).as_bytes())
        }
        Bson::DateTime(value) => output.extend_from_slice(
            crate::expression::diagnostic_date(value.timestamp_millis()).as_bytes(),
        ),
        Bson::ObjectId(value) => output.extend_from_slice(value.to_hex().as_bytes()),
        Bson::Binary(value) => {
            output.extend_from_slice(format!("BinData({}, \"", u8::from(value.subtype)).as_bytes());
            for byte in &value.bytes {
                output.extend_from_slice(format!("{byte:02X}").as_bytes());
            }
            output.extend_from_slice(b"\")");
        }
        value => crate::bson_diagnostic::value(output, value)?,
    }
    Ok(())
}

fn error(code: i32, message: impl Into<String>) -> Error {
    let name = match code {
        40191 => "Location40191",
        40192 => "Location40192",
        40193 => "Location40193",
        40195 => "Location40195",
        40196 => "Location40196",
        40198 => "Location40198",
        40199 => "Location40199",
        40200 => "Location40200",
        40201 => "Location40201",
        40202 => "Location40202",
        _ => unreachable!("bucket error codes are explicit"),
    };
    Error::new(code, name, message)
}
