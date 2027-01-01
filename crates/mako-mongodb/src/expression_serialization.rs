//! Canonical planner expressions retain shared constants until BSON validation.
use super::{arrays::Function, control::Control, Expression};
use crate::{error::Result, expression_value::Value};
use bson::Bson;
use std::collections::HashMap;

impl Expression {
    pub fn validate_serialization(&self) -> Result<()> {
        self.serialize_for_plan()?.validate_planned_expression()
    }

    /// Native plans resolve system slots before opening their source cursor.
    pub fn validate_native_builtins(&mut self) -> Result<()> {
        let mut result = Ok(());
        self.visit_if(&mut |expression| {
            if result.is_err() {
                return false;
            }
            if let Self::UnavailableBuiltin(reference) = expression {
                let id = match reference.name.as_bytes() {
                    b"NOW" => -4,
                    b"CLUSTER_TIME" => -5,
                    b"JS_SCOPE" => -6,
                    b"USER_ROLES" => -8,
                    _ => unreachable!("only unresolved system constants reach native planning"),
                };
                result = Err(crate::error::Error::new(
                    5611301,
                    "Location5611301",
                    format!(
                        "Builtin variable '{}' (id={id}) is not available",
                        reference.serialized()
                    ),
                )
                .before_execution());
                return false;
            }
            true
        });
        result
    }

    pub fn validate_native_constants(&mut self) -> Result<()> {
        let mut result = Ok(());
        let mut checked = HashMap::new();
        self.visit_if(&mut |expression| {
            if result.is_err() {
                return false;
            }
            if let Self::Constant(value) = expression {
                result = checked
                    .entry(value.identity())
                    .or_insert_with(|| value.validate_planned_field())
                    .clone();
            }
            if let Self::DateParts(function) = expression {
                result = function.validate_native();
            }
            if let Self::DateFromString(function) = expression {
                result = function.validate_native();
            }
            if let Self::DateToString(function) = expression {
                result = function.validate_native();
            }
            if let Self::Regex(function) = expression {
                result = function.validate_native();
            }
            true
        });
        result
    }

    pub fn serialize_for_plan(&self) -> Result<Value> {
        Ok(match self {
            Self::Constant(value) => {
                if value.is_missing() {
                    string("$$REMOVE")?
                } else {
                    object([("$const", value.clone())])
                }
            }
            Self::DistinctPath(path) => unary(
                "$_internalFindAllValuesAtPath",
                &Self::Constant(string(path.serialize())?),
            )?,
            Self::Field(path)
            | Self::Variable(_, path)
            | Self::BoundVariable(_, path)
            | Self::MissingSearchMetadata(path)
            | Self::UnavailableBuiltin(path) => string(path.serialized())?,
            Self::Remove => string("$$REMOVE")?,
            Self::EmptyGroupRoot => string("$$ROOT")?,
            Self::Array { values, .. } => array(values)?,
            // Empty object operands parse as constants even when their parent
            // defers child optimization.
            Self::Object { fields, .. } if fields.is_empty() => {
                object([("$const", Value::object(Vec::new()))])
            }
            Self::Object { fields, .. } => Value::object(
                fields
                    .iter()
                    .map(|(name, expression)| Ok((name.clone(), expression.serialize_for_plan()?)))
                    .collect::<Result<_>>()?,
            ),
            Self::Slice(values) => nary("$slice", values)?,
            Self::Compare(operator, values, _) => nary(operator.name(), values.as_slice())?,
            Self::Inspect(operator, value) => unary(operator.name(), value)?,
            Self::Random => object([("$rand", Value::object(Vec::new()))]),
            Self::Javascript(function) if function.emit => object([(
                "$_internalJsEmit",
                object([
                    ("eval", string(function.body.clone())?),
                    ("this", function.args.serialize_for_plan()?),
                ]),
            )]),
            Self::Javascript(function) => object([(
                "$function",
                object([
                    ("body", string(function.body.clone())?),
                    ("args", function.args.serialize_for_plan()?),
                    ("lang", string("js")?),
                ]),
            )]),
            Self::RandVal => object([("$meta", string("randVal")?)]),
            Self::GeoDistance => object([("$meta", string("geoNearDistance")?)]),
            Self::TextScore => object([("$meta", string("textScore")?)]),
            Self::FusionScore => object([("$meta", string("score")?)]),
            Self::FusionDetails => object([("$meta", string("scoreDetails")?)]),
            Self::RecordId => object([("$meta", string("recordId")?)]),
            Self::IndexKey => object([("$meta", string("indexKey")?)]),
            Self::SortKey => object([("$meta", string("sortKey")?)]),
            Self::GeoPoint => object([("$meta", string("geoNearPoint")?)]),
            Self::HashedIndex(value) => {
                object([("$toHashedIndexKey", value.serialize_for_plan()?)])
            }
            Self::ArrayFunction(function) => match function {
                Function::At(values) => nary("$arrayElemAt", values.as_slice())?,
                Function::In(values) => nary("$in", values.as_slice())?,
                Function::First(value) => unary("$first", value)?,
                Function::Last(value) => unary("$last", value)?,
                Function::Size(value) => unary("$size", value)?,
            },
            Self::Accumulator(function) => nary(function.name(), &function.operands)?,
            Self::Math(function) => nary(function.name(), &function.operands)?,
            Self::Bitwise(function) => nary(function.name(), &function.operands)?,
            Self::BinaryMath(function) => nary(function.name(), function.operands.as_slice())?,
            Self::Rounding(function) => nary(function.name(), &function.operands)?,
            Self::Sequence(function) => nary(function.name(), &function.operands)?,
            Self::Strings(function) => nary(function.name(), &function.operands)?,
            Self::StringPositions(function) => nary(function.name(), &function.operands)?,
            Self::Replace(function) => object([(
                function.name(),
                object([
                    ("input", function.operands[0].serialize_for_plan()?),
                    ("find", function.operands[1].serialize_for_plan()?),
                    ("replacement", function.operands[2].serialize_for_plan()?),
                ]),
            )]),
            Self::Regex(function) => {
                let mut fields = vec![
                    ("input", function.input.serialize_for_plan()?),
                    ("regex", function.pattern.serialize_for_plan()?),
                ];
                if let Some(options) = &function.options {
                    fields.push(("options", options.serialize_for_plan()?));
                }
                object([(function.name(), object(fields))])
            }
            Self::Trim(function) => {
                let mut fields = vec![("input", function.input.serialize_for_plan()?)];
                if let Some(chars) = &function.chars {
                    fields.push(("chars", chars.serialize_for_plan()?));
                }
                object([(function.name(), object(fields))])
            }
            Self::Set(function) => nary(function.name(), &function.operands)?,
            Self::Lookup(function) => nary(function.name(), &function.operands)?,
            Self::UnaryMath(function) => unary(function.name(), &function.operand)?,
            Self::Conversion(function) => unary(function.name(), &function.operand)?,
            Self::DateFromParts(function) => {
                let mut fields = Vec::new();
                for (name, child) in super::date_from_parts::NAMES.iter().zip(&function.children) {
                    if let Some(child) = child {
                        fields.push((*name, child.serialize_for_plan()?));
                    }
                }
                object([("$dateFromParts", object(fields))])
            }
            Self::DateFromString(function) => {
                let mut fields = Vec::new();
                for (name, child) in super::date_from_string::NAMES
                    .iter()
                    .zip(&function.children)
                {
                    if let Some(child) = child {
                        fields.push((*name, child.serialize_for_plan()?));
                    }
                }
                object([("$dateFromString", object(fields))])
            }
            Self::DateToString(function) => {
                let mut fields = Vec::new();
                for (name, child) in super::date_to_string::NAMES.iter().zip(&function.children) {
                    if let Some(child) = child {
                        fields.push((*name, child.serialize_for_plan()?));
                    }
                }
                object([("$dateToString", object(fields))])
            }
            Self::DateArithmetic(function) => {
                let mut fields = Vec::new();
                for (name, child) in super::date_arithmetic::NAMES.iter().zip(&function.children) {
                    if let Some(child) = child {
                        fields.push((*name, child.serialize_for_plan()?));
                    }
                }
                object([(function.name(), object(fields))])
            }
            Self::DateDiff(function) => {
                let mut fields = Vec::new();
                for (name, child) in super::date_diff::NAMES.iter().zip(&function.children) {
                    if let Some(child) = child {
                        fields.push((*name, child.serialize_for_plan()?));
                    }
                }
                object([("$dateDiff", object(fields))])
            }
            Self::DateTrunc(function) => {
                let mut fields = Vec::new();
                for (name, child) in super::date_trunc::NAMES.iter().zip(&function.children) {
                    if let Some(child) = child {
                        fields.push((*name, child.serialize_for_plan()?));
                    }
                }
                object([("$dateTrunc", object(fields))])
            }
            Self::DateParts(function) => {
                let mut fields = vec![("date", function.input.serialize_for_plan()?)];
                for (name, child) in [
                    ("timezone", &function.timezone),
                    ("iso8601", &function.iso8601),
                ] {
                    if let Some(child) = child {
                        fields.push((name, child.serialize_for_plan()?));
                    }
                }
                object([(function.name(), object(fields))])
            }
            Self::Cast(function) => {
                let mut fields = vec![
                    ("input", function.input.serialize_for_plan()?),
                    ("to", function.target.serialize_for_plan()?),
                ];
                for (name, child) in [
                    ("format", &function.format),
                    ("onError", &function.on_error),
                    ("onNull", &function.on_null),
                ] {
                    if let Some(child) = child {
                        fields.push((name, child.serialize_for_plan()?));
                    }
                }
                object([("$convert", object(fields))])
            }
            Self::Measure(function) => unary(function.name(), &function.operand)?,
            Self::SortArray(function) => object([(
                "$sortArray",
                object([
                    ("input", function.input.serialize_for_plan()?),
                    ("sortBy", function.sort_by.clone()),
                ]),
            )]),
            Self::FieldFunction(function) => {
                let mut fields = vec![
                    ("field", function.field.serialize_for_plan()?),
                    ("input", function.input.serialize_for_plan()?),
                ];
                if let Some(value) = &function.value {
                    fields.push(("value", value.serialize_for_plan()?));
                }
                object([(
                    if function.value.is_some() {
                        "$setField"
                    } else {
                        "$getField"
                    },
                    object(fields),
                )])
            }
            Self::Bounded(function) => object([(
                function.name(),
                object([
                    (
                        "n",
                        function
                            .dependency_n
                            .as_ref()
                            .unwrap_or(&function.n)
                            .serialize_for_plan()?,
                    ),
                    (
                        "input",
                        function
                            .dependency_input
                            .as_ref()
                            .unwrap_or(&function.input)
                            .serialize_for_plan()?,
                    ),
                ]),
            )]),
            Self::Quantile(function) => {
                let mut fields = vec![(
                    "input",
                    function
                        .dependency_input
                        .as_ref()
                        .unwrap_or(&function.input)
                        .serialize_for_plan()?,
                )];
                if !function.median {
                    fields.push((
                        "p",
                        Value::array(
                            function
                                .probabilities
                                .iter()
                                .map(|p| Value::from_bson(Bson::Double(*p)))
                                .collect::<Result<_>>()?,
                        ),
                    ));
                }
                fields.push(("method", string("approximate")?));
                object([(
                    if function.median {
                        "$median"
                    } else {
                        "$percentile"
                    },
                    object(fields),
                )])
            }
            Self::Let(function) => object([(
                "$let",
                object([
                    (
                        "vars",
                        Value::object(
                            function
                                .bindings
                                .iter()
                                .map(|(id, value)| {
                                    Ok((
                                        function.binding_names[id].clone(),
                                        value.serialize_for_plan()?,
                                    ))
                                })
                                .collect::<Result<_>>()?,
                        ),
                    ),
                    ("in", function.body.serialize_for_plan()?),
                ]),
            )]),
            Self::Iteration(function) => {
                let mut fields = vec![("input", function.input.serialize_for_plan()?)];
                if let Some(initial) = &function.initial {
                    fields.push(("initialValue", initial.serialize_for_plan()?));
                    fields.push(("in", function.body.serialize_for_plan()?));
                } else {
                    fields.push(("as", string(&function.variable_name)?));
                    fields.push((
                        if function.name() == "$map" {
                            "in"
                        } else {
                            "cond"
                        },
                        function.body.serialize_for_plan()?,
                    ));
                }
                if let Some(limit) = &function.limit {
                    fields.push(("limit", limit.serialize_for_plan()?));
                }
                object([(function.name(), object(fields))])
            }
            Self::Zip(function) => object([(
                "$zip",
                object([
                    ("inputs", array(&function.inputs)?),
                    ("defaults", array(&function.defaults)?),
                    (
                        "useLongestLength",
                        Value::from_bson(Bson::Boolean(function.longest))?,
                    ),
                ]),
            )]),
            Self::Control(control) => match control {
                Control::Boolean {
                    conjunction,
                    operands,
                    coerce,
                } => nary(
                    if *coerce || *conjunction {
                        "$and"
                    } else {
                        "$or"
                    },
                    operands,
                )?,
                Control::IfNull(operands) => nary("$ifNull", operands)?,
                Control::Not(value) => unary("$not", value)?,
                Control::Cond(values) => nary("$cond", values.as_slice())?,
                Control::Switch {
                    branches, default, ..
                } => {
                    let branches = branches
                        .iter()
                        .map(|(case, then)| {
                            Ok(object([
                                ("case", case.serialize_for_plan()?),
                                ("then", then.serialize_for_plan()?),
                            ]))
                        })
                        .collect::<Result<Vec<_>>>()?;
                    let mut fields = vec![("branches", Value::array(branches))];
                    if let Some(value) = default {
                        fields.push(("default", value.serialize_for_plan()?));
                    }
                    object([("$switch", object(fields))])
                }
            },
        })
    }
}

fn object(fields: impl IntoIterator<Item = (impl Into<bson::FieldName>, Value)>) -> Value {
    Value::object(
        fields
            .into_iter()
            .map(|(name, value)| (name.into(), value))
            .collect(),
    )
}
fn string(value: impl Into<bson::FieldName>) -> Result<Value> {
    Value::from_bson(Bson::from(value.into()))
}
fn array(values: &[Expression]) -> Result<Value> {
    Ok(Value::array(
        values
            .iter()
            .map(Expression::serialize_for_plan)
            .collect::<Result<_>>()?,
    ))
}
fn nary(name: &str, values: &[Expression]) -> Result<Value> {
    Ok(object([(name, array(values)?)]))
}
fn unary(name: &str, value: &Expression) -> Result<Value> {
    nary(name, std::slice::from_ref(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_constants_are_checked_without_expanding_their_bson() {
        let mut value = Value::int32(0);
        for _ in 0..64 {
            value = Value::object(vec![("a".into(), value.clone()), ("b".into(), value)]);
        }
        assert_eq!(value.bytes(), usize::MAX);
        let mut expression = Expression::Constant(value);
        assert_eq!(expression.validate_serialization().unwrap_err().code, 13548);
        assert_eq!(
            expression.validate_native_constants().unwrap_err().code,
            13548
        );
    }

    #[test]
    fn substring_alias_has_the_byte_operator_plan_name() {
        let context = super::super::Context::default();
        for (input, canonical) in [
            ("$substr", "$substrBytes"),
            ("$substrBytes", "$substrBytes"),
            ("$substrCP", "$substrCP"),
        ] {
            let spec = bson::doc! {input:["$description", 2, 11]};
            let expr = Expression::parse(&spec.into(), &context)
                .unwrap()
                .optimize()
                .unwrap();
            let plan = expr
                .serialize_for_plan()
                .unwrap()
                .materialize(1024)
                .unwrap();
            assert_eq!(
                plan,
                bson::Bson::Document(bson::doc! {
                    canonical:["$description", {"$const":2}, {"$const":11}]
                })
            );
        }
    }

    #[test]
    fn canonical_expressions_match_reference_bson() {
        let mut differences = Vec::new();
        for (index, line) in include_str!("../tests/fixtures/planner_canonical_expression.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let (input, expected) = line.split_once('\t').unwrap();
            let input = decode(input);
            let context = super::super::Context::default()
                .bind_let(input.get_document("vars").unwrap())
                .unwrap();
            let expression = Expression::parse(input.get("r").unwrap(), &context)
                .unwrap()
                .optimize()
                .unwrap();
            let value = expression
                .serialize_for_plan()
                .unwrap()
                .materialize(crate::MAX_BSON_BYTES)
                .unwrap();
            let actual = bson::doc! {"r": value};
            let expected = decode(expected);
            if crate::codec::encode(&actual).unwrap() != crate::codec::encode(&expected).unwrap() {
                differences.push(format!(
                    "row {index}: {input:?}, actual {actual:?}, expected {expected:?}"
                ));
            }
        }
        assert!(
            differences.is_empty(),
            "{} canonical differences: {differences:#?}",
            differences.len()
        );
    }
    fn decode(text: &str) -> bson::Document {
        let bytes = text
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect::<Vec<_>>();
        crate::codec::decode(&bytes).unwrap()
    }
}
