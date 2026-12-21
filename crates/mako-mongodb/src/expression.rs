//! Expression evaluation shared by projections and update pipelines. Operators
//! are registered explicitly so unknown expressions never become literal objects.
use crate::error::{Error, Result};
use crate::expression_value::{Data, Value};
use bson::Bson;

pub(crate) fn diagnostic_double(value: f64) -> String {
    string_format::double(value)
}

pub(crate) fn diagnostic_date(millis: i64) -> String {
    string_format::date(millis, true).unwrap_or_else(|_| "illegal date".into())
}

#[path = "expression_accumulator.rs"]
mod accumulators;
#[path = "expression_array.rs"]
mod arrays;
#[path = "expression_binary_math.rs"]
mod binary_math;
#[path = "expression_bitwise.rs"]
mod bitwise;
#[path = "expression_n.rs"]
mod bounded;
#[path = "expression_cast.rs"]
mod cast;
#[path = "expression_compare.rs"]
mod comparison;
#[path = "expression_control.rs"]
mod control;
#[path = "expression_conversion.rs"]
mod conversion;
#[path = "expression_date_arithmetic.rs"]
mod date_arithmetic;
#[path = "expression_distinct_path.rs"]
mod distinct_path;
pub(crate) use date_arithmetic::{add_millis, time_unit};
#[path = "expression_date_diff.rs"]
mod date_diff;
#[path = "expression_date_from_parts.rs"]
mod date_from_parts;
#[path = "expression_date_from_string.rs"]
mod date_from_string;
#[path = "expression_date_parts.rs"]
mod date_parts;
#[path = "expression_date_to_string.rs"]
mod date_to_string;
#[path = "expression_date_trunc.rs"]
mod date_trunc;
#[path = "expression_field.rs"]
mod fields;
#[path = "expression_hashed_index.rs"]
mod hashed_index;
#[path = "expression_function.rs"]
mod javascript;
pub(crate) use hashed_index::key as hashed_index_key;
#[path = "expression_initializer.rs"]
mod initializer;
#[path = "expression_type.rs"]
mod inspection;
#[path = "expression_iteration.rs"]
mod iteration;
#[path = "expression_literal.rs"]
mod literals;
#[path = "expression_let.rs"]
mod local;
#[path = "expression_lookup.rs"]
mod lookup;
#[path = "expression_math.rs"]
mod math;
#[path = "expression_measure.rs"]
mod measure;
#[path = "expression_paths.rs"]
mod paths;
#[path = "expression_reference.rs"]
mod reference;
use reference::Reference;
#[path = "expression_quantile.rs"]
mod quantiles;
#[path = "expression_random.rs"]
mod random;
#[path = "expression_redact.rs"]
mod redact;
#[path = "expression_regex.rs"]
mod regex;
pub(crate) use redact::Redact;
#[path = "expression_replace.rs"]
mod replace;
#[path = "expression_round.rs"]
mod rounding;
#[path = "expression_scope.rs"]
mod scope;
#[path = "expression_sequence.rs"]
mod sequence;
#[path = "expression_serialization.rs"]
mod serialization;
#[path = "expression_sort_array.rs"]
mod sort_array;
#[path = "expression_string_format.rs"]
mod string_format;
#[path = "expression_string_positions.rs"]
mod string_positions;
#[path = "expression_strings.rs"]
mod strings;
#[path = "expression_trim.rs"]
mod trim;
#[path = "expression_zip.rs"]
mod zip;
use scope::Scope;
#[path = "expression_set.rs"]
mod sets;
#[path = "expression_unary_math.rs"]
mod unary_math;
pub(crate) use comparison::compare_values;
pub(crate) use paths::Dependencies;

pub(crate) const MAX_RESULT_BYTES: usize = crate::MAX_BSON_BYTES + 16 * 1024;

#[path = "expression_context.rs"]
mod context;
pub(crate) use context::Context;

#[derive(Clone)]
pub(crate) enum Expression {
    Constant(Value),
    // Bound command variables remain references until optimization visits them.
    // Operators that defer child optimization must not serialize their values.
    BoundVariable(Option<Value>, Reference),
    Field(Reference),
    DistinctPath(Box<distinct_path::Path>),
    Variable(usize, Reference),
    Let(Box<local::Function>),
    Iteration(Box<iteration::Function>),
    Zip(Box<zip::Function>),
    SortArray(Box<sort_array::Function>),
    Javascript(Box<javascript::Function>),
    Array {
        values: Vec<Expression>,
        classic: bool,
    },
    Object {
        fields: Vec<(bson::FieldName, Expression)>,
        classic: bool,
    },
    Remove,
    // An unbound search variable remains dynamic in ordinary queries.
    MissingSearchMetadata(Reference),
    UnavailableBuiltin(Reference),
    EmptyGroupRoot,
    Slice(Vec<Expression>),
    Control(control::Control),
    Compare(comparison::Operator, Box<[Expression; 2]>, bool),
    Inspect(inspection::Operator, Box<Expression>),
    HashedIndex(Box<Expression>),
    Random,
    RandVal,
    GeoDistance,
    TextScore,
    FusionScore,
    FusionDetails,
    RecordId,
    IndexKey,
    SortKey,
    GeoPoint,
    ArrayFunction(arrays::Function),
    Quantile(Box<quantiles::Quantile>),
    Accumulator(accumulators::Function),
    Math(math::Function),
    Bitwise(bitwise::Function),
    Measure(measure::Function),
    Sequence(sequence::Function),
    Strings(strings::Function),
    StringPositions(string_positions::Function),
    Trim(Box<trim::Function>),
    Replace(Box<replace::Function>),
    Regex(Box<regex::Function>),
    Set(sets::Function),
    Lookup(lookup::Function),
    Conversion(conversion::Function),
    Cast(Box<cast::Function>),
    DateParts(Box<date_parts::Function>),
    DateFromParts(Box<date_from_parts::Function>),
    DateFromString(Box<date_from_string::Function>),
    DateToString(Box<date_to_string::Function>),
    DateArithmetic(Box<date_arithmetic::Function>),
    DateDiff(Box<date_diff::Function>),
    DateTrunc(Box<date_trunc::Function>),
    FieldFunction(fields::Function),
    BinaryMath(binary_math::Function),
    UnaryMath(unary_math::Function),
    Rounding(rounding::Function),
    Bounded(Box<bounded::Function>),
}

impl Expression {
    pub fn field(parts: Vec<bson::FieldName>) -> Self {
        Self::Field(Reference {
            name: "CURRENT".into(),
            parts,
        })
    }

    pub fn identifier_bounds(&self) -> Result<Option<crate::index_bounds::Bounds>> {
        let Some((code, value)) = self.identifier_comparison() else {
            return Ok(None);
        };
        crate::query::bounds::computed_comparison(code, &value).map(Some)
    }

    pub(crate) fn identifier_comparison(&self) -> Option<(i8, Bson)> {
        self.index_comparison()
            .and_then(|(path, code, value)| (path == ["_id"]).then_some((code, value)))
    }

    /// A comparison against a bound constant, including a $lookup variable
    /// that has become constant for this execution of the foreign pipeline.
    pub(crate) fn index_comparison(&self) -> Option<(&[bson::FieldName], i8, Bson)> {
        use comparison::Operator;
        let Self::Compare(operator, parts, _) = self else {
            return None;
        };
        let (path, value, reversed) = match parts.as_ref() {
            [Self::Field(path), Self::Constant(value)] => (path, value, false),
            [Self::Constant(value), Self::Field(path)] => (path, value, true),
            _ => return None,
        };
        if path.is_empty()
            || (path.name != "CURRENT" && path.name != "ROOT")
            || matches!(
                value.data(),
                Data::Missing | Data::Array(_) | Data::Scalar(Bson::Undefined)
            )
        {
            return None;
        }
        let code = match operator {
            Operator::Eq => 0,
            Operator::Gt => 2,
            Operator::Gte => 1,
            Operator::Lt => -2,
            Operator::Lte => -1,
            _ => return None,
        };
        // Large shared constants remain legal expression inputs. Declining an
        // index rewrite must not materialize them or add a query-size error.
        let Ok(value) = value.materialize(crate::MAX_BSON_BYTES) else {
            return None;
        };
        Some((path, if reversed { -code } else { code }, value))
    }

    pub fn optimize(self) -> Result<Self> {
        self.optimize_tracking(&mut false)
    }

    /// Group execution retains compatibility decisions made while parsing and
    /// optimizing, including expressions later removed from a dead branch.
    pub fn optimize_for_group(self, classic: &mut bool) -> Result<Self> {
        *classic |= self.parsed_classic_group();
        self.optimize_tracking(classic)
    }

    pub fn parsed_classic_group(&self) -> bool {
        use control::Control;
        match self {
            Self::ArrayFunction(_)
            | Self::Slice(_)
            | Self::Quantile(_)
            | Self::Accumulator(_)
            | Self::Bounded(_)
            | Self::Bitwise(_)
            | Self::Iteration(_)
            | Self::Zip(_)
            | Self::Javascript(_)
            | Self::DistinctPath(_)
            | Self::Cast(_)
            | Self::FieldFunction(_) => true,
            Self::Inspect(inspection::Operator::Type, _) => true,
            Self::HashedIndex(_)
            | Self::Random
            | Self::RandVal
            | Self::GeoDistance
            | Self::TextScore
            | Self::FusionScore
            | Self::FusionDetails
            | Self::RecordId
            | Self::IndexKey
            | Self::SortKey
            | Self::GeoPoint => true,
            Self::Measure(function) => {
                function.requires_classic() || function.operand.parsed_classic_group()
            }
            Self::Let(function) => function.parsed_classic_group(),
            Self::Replace(function) => {
                function.requires_classic()
                    || function.operands.iter().any(Self::parsed_classic_group)
            }
            Self::DateFromParts(function) => function
                .children
                .iter()
                .flatten()
                .any(Self::parsed_classic_group),
            Self::DateFromString(function) => function
                .children
                .iter()
                .flatten()
                .any(Self::parsed_classic_group),
            Self::DateToString(function) => function
                .children
                .iter()
                .flatten()
                .any(Self::parsed_classic_group),
            Self::DateArithmetic(function) => function
                .children
                .iter()
                .flatten()
                .any(Self::parsed_classic_group),
            Self::DateDiff(function) => function
                .children
                .iter()
                .flatten()
                .any(Self::parsed_classic_group),
            Self::DateTrunc(function) => function
                .children
                .iter()
                .flatten()
                .any(Self::parsed_classic_group),
            Self::DateParts(function) => {
                function.input.parsed_classic_group()
                    || [&function.timezone, &function.iso8601]
                        .into_iter()
                        .flatten()
                        .any(Self::parsed_classic_group)
            }
            Self::Regex(function) => {
                function.input.parsed_classic_group()
                    || function.pattern.parsed_classic_group()
                    || function
                        .options
                        .as_ref()
                        .is_some_and(Self::parsed_classic_group)
            }
            Self::SortArray(function) => function.input.parsed_classic_group(),
            Self::Trim(function) => {
                function.input.parsed_classic_group()
                    || function
                        .chars
                        .as_ref()
                        .is_some_and(Self::parsed_classic_group)
            }
            Self::Inspect(_, value) => value.parsed_classic_group(),
            Self::Sequence(function) => function.operands.iter().any(Self::parsed_classic_group),
            Self::Strings(function) => {
                function.requires_classic()
                    || function.operands.iter().any(Self::parsed_classic_group)
            }
            Self::StringPositions(function) => {
                function.requires_classic()
                    || function.operands.iter().any(Self::parsed_classic_group)
            }
            Self::Conversion(function) => function.operand.parsed_classic_group(),
            Self::Lookup(function) => {
                function.requires_classic()
                    || function.operands.iter().any(Self::parsed_classic_group)
            }
            Self::Set(function) => {
                function.requires_classic()
                    || function.operands.iter().any(Self::parsed_classic_group)
            }
            Self::Math(function) => function.operands.iter().any(Self::parsed_classic_group),
            Self::BinaryMath(function) => {
                function.requires_classic()
                    || function.operands.iter().any(Self::parsed_classic_group)
            }
            Self::UnaryMath(function) => function.operand.parsed_classic_group(),
            Self::Rounding(function) => function.operands.iter().any(Self::parsed_classic_group),
            Self::Array { values, .. } => values.iter().any(Self::parsed_classic_group),
            Self::Object { fields, .. } => {
                fields.iter().any(|(_, value)| value.parsed_classic_group())
            }
            Self::Compare(_, values, _) => values.iter().any(Self::parsed_classic_group),
            Self::Control(value) => match value {
                Control::Boolean { operands, .. } | Control::IfNull(operands) => {
                    operands.iter().any(Self::parsed_classic_group)
                }
                Control::Not(value) => value.parsed_classic_group(),
                Control::Cond(values) => values.iter().any(Self::parsed_classic_group),
                Control::Switch {
                    branches, default, ..
                } => {
                    branches.iter().any(|(case, then)| {
                        case.parsed_classic_group() || then.parsed_classic_group()
                    }) || default
                        .as_ref()
                        .is_some_and(|value| value.parsed_classic_group())
                }
            },
            Self::Constant(_)
            | Self::BoundVariable(_, _)
            | Self::Field(_)
            | Self::Variable(_, _)
            | Self::Remove
            | Self::MissingSearchMetadata(_)
            | Self::UnavailableBuiltin(_)
            | Self::EmptyGroupRoot => false,
        }
    }

    fn optimize_tracking(self, classic: &mut bool) -> Result<Self> {
        let expression = match self {
            // Redaction actions are scoped system variables. Retain their
            // names through optimization, including in a folded $cond.
            Self::BoundVariable(value, path)
                if matches!(path.name.as_str(), Some("KEEP" | "PRUNE" | "DESCEND")) =>
            {
                Self::BoundVariable(value, path)
            }
            Self::BoundVariable(value, _) => value.map(Self::Constant).unwrap_or(Self::Remove),
            Self::Let(function) => function.optimize(classic)?,
            Self::Iteration(function) => Self::Iteration(Box::new(function.optimize(classic)?)),
            Self::Zip(function) => Self::Zip(Box::new(function.optimize(classic)?)),
            Self::SortArray(function) => Self::SortArray(Box::new(function.optimize(classic)?)),
            Self::Javascript(mut function) => {
                function.args = function.args.optimize_tracking(classic)?;
                Self::Javascript(function)
            }
            Self::Accumulator(function) => Self::Accumulator(function.optimize(classic)?),
            Self::Math(function) => Self::Math(function.optimize(classic)?),
            Self::Bitwise(function) => Self::Bitwise(function.optimize(classic)?),
            Self::Measure(function) => Self::Measure(function.optimize(classic)?),
            Self::Sequence(function) => Self::Sequence(function.optimize(classic)?),
            Self::Strings(function) => Self::Strings(function.optimize(classic)?),
            Self::StringPositions(function) => Self::StringPositions(function.optimize(classic)?),
            Self::Trim(function) => Self::Trim(Box::new(function.optimize(classic)?)),
            Self::Replace(function) => Self::Replace(Box::new(function.optimize(classic)?)),
            Self::Regex(function) => Self::Regex(Box::new(function.optimize(classic)?)),
            Self::Set(function) => Self::Set(function.optimize(classic)?),
            Self::Lookup(function) => function.optimize(classic)?,
            Self::Conversion(function) => Self::Conversion(function.optimize(classic)?),
            Self::Cast(function) => Self::Cast(Box::new(function.optimize(classic)?)),
            Self::DateParts(function) => function.optimize(classic)?,
            Self::DateFromParts(function) => function.optimize(classic)?,
            Self::DateFromString(function) => function.optimize(classic)?,
            Self::DateToString(function) => function.optimize(classic)?,
            Self::DateArithmetic(function) => function.optimize(classic)?,
            Self::DateDiff(function) => function.optimize(classic)?,
            Self::DateTrunc(function) => function.optimize(classic)?,
            Self::BinaryMath(function) => Self::BinaryMath(function.optimize(classic)?),
            Self::UnaryMath(function) => Self::UnaryMath(function.optimize(classic)?),
            Self::Rounding(function) => Self::Rounding(function.optimize(classic)?),
            Self::ArrayFunction(function) => Self::ArrayFunction(function.optimize()?),
            Self::Inspect(operator, operand) => {
                Self::Inspect(operator, Box::new(operand.optimize_tracking(classic)?))
            }
            Self::Compare(operator, parts, execution) => {
                let [left, right] = *parts;
                Self::Compare(
                    operator,
                    Box::new([
                        left.optimize_tracking(classic)?,
                        right.optimize_tracking(classic)?,
                    ]),
                    execution,
                )
            }
            Self::Control(value) => value.optimize(classic)?,
            Self::Array {
                values,
                classic: execution,
            } => Self::Array {
                values: values
                    .into_iter()
                    .map(|value| value.optimize_tracking(classic))
                    .collect::<Result<_>>()?,
                classic: execution,
            },
            Self::Slice(values) => Self::Slice(
                values
                    .into_iter()
                    .map(|value| value.optimize_tracking(classic))
                    .collect::<Result<_>>()?,
            ),
            Self::Object {
                fields,
                classic: execution,
            } => Self::Object {
                fields: fields
                    .into_iter()
                    .map(|(name, expression)| Ok((name, expression.optimize_tracking(classic)?)))
                    .collect::<Result<_>>()?,
                classic: execution,
            },
            value => value,
        };
        if !matches!(expression, Self::Constant(_) | Self::Remove) && expression.is_constant() {
            return Ok(expression
                .evaluate(&Value::object(Vec::new()), None)?
                .map(Self::Constant)
                .unwrap_or(Self::Remove));
        }
        Ok(expression)
    }

    pub fn is_constant(&self) -> bool {
        match self {
            Self::Constant(_) | Self::Remove => true,
            Self::Field(_)
            | Self::DistinctPath(_)
            | Self::BoundVariable(_, _)
            | Self::Variable(_, _)
            | Self::Let(_)
            | Self::Iteration(_)
            | Self::Zip(_)
            | Self::SortArray(_)
            | Self::Javascript(_)
            | Self::MissingSearchMetadata(_)
            | Self::UnavailableBuiltin(_)
            | Self::EmptyGroupRoot => false,
            Self::Array { values, .. } | Self::Slice(values) => {
                values.iter().all(Self::is_constant)
            }
            Self::Object { fields, .. } => fields.iter().all(|(_, value)| value.is_constant()),
            Self::Control(value) => value.is_constant(),
            Self::Compare(_, parts, _) => parts.iter().all(Self::is_constant),
            Self::Inspect(_, operand) => operand.is_constant(),
            Self::ArrayFunction(function) => function.is_constant(),
            Self::Accumulator(function) => function.is_constant(),
            Self::Math(function) => function.is_constant(),
            Self::Bitwise(function) => function.is_constant(),
            Self::Measure(function) => function.operand.is_constant(),
            Self::Sequence(function) => function.is_constant(),
            Self::Strings(function) => function.is_constant(),
            Self::StringPositions(function) => function.is_constant(),
            Self::Trim(function) => function.is_constant(),
            Self::Replace(_)
            | Self::Regex(_)
            | Self::HashedIndex(_)
            | Self::Random
            | Self::RandVal
            | Self::GeoDistance
            | Self::TextScore
            | Self::FusionScore
            | Self::FusionDetails
            | Self::RecordId
            | Self::IndexKey
            | Self::SortKey
            | Self::GeoPoint => false,
            Self::Set(function) => function.is_constant(),
            Self::Lookup(function) => function.is_constant(),
            Self::Conversion(function) => function.operand.is_constant(),
            Self::Cast(function) => function.is_constant(),
            Self::DateParts(function) => function.is_constant(),
            Self::DateFromParts(function) => function.is_constant(),
            Self::DateFromString(function) => function.is_constant(),
            Self::DateToString(function) => function.is_constant(),
            Self::DateArithmetic(function) => function.is_constant(),
            Self::DateDiff(function) => function.is_constant(),
            Self::DateTrunc(function) => function.is_constant(),
            Self::BinaryMath(function) => function.is_constant(),
            Self::UnaryMath(function) => function.operand.is_constant(),
            Self::Rounding(function) => function.operands.iter().all(Self::is_constant),
            // Quantile and N expressions defer their input evaluation, including
            // constant branches and errors, until a document is visited.
            Self::Quantile(_) | Self::Bounded(_) | Self::FieldFunction(_) => false,
        }
    }

    pub fn evaluate_bool(&self, root: &Value) -> Result<bool> {
        control::truthy(self.evaluate(root, None)?.as_ref())
    }

    pub fn parse(value: &Bson, context: &Context) -> Result<Self> {
        match value {
            value
                if value
                    .as_string_bytes()
                    .is_some_and(|value| value.starts_with(b"$")) =>
            {
                context.parse_reference(value.as_string_bytes().unwrap())
            }
            Bson::Array(values) => Ok(Self::Array {
                values: values
                    .iter()
                    .map(|value| Self::parse(value, context))
                    .collect::<Result<_>>()?,
                classic: true,
            }),
            Bson::Document(document) => {
                if let Some((operator, value)) = document
                    .iter()
                    .next()
                    .filter(|(name, _)| name.starts_with('$'))
                {
                    if document.len() != 1 {
                        let mut message =
                            b"An object representing an expression must have exactly one field: "
                                .to_vec();
                        crate::bson_diagnostic::document(&mut message, document)?;
                        return Err(Error::from_bytes(15983, "Location15983", message));
                    }
                    let operator = operator.as_str().ok_or_else(|| {
                        let mut message = b"Unrecognized expression '".to_vec();
                        message.extend_from_slice(operator.as_bytes());
                        message.push(b'\'');
                        Error::from_bytes(168, "InvalidPipelineOperator", message)
                    })?;
                    if operator == "$function" && context.is_validator() {
                        return Err(Error::new(
                            4660800,
                            "Location4660800",
                            "$function cannot be used inside a validator.",
                        ));
                    }
                    match operator {
                        "$_internalJsEmit" if !context.is_validator() => Ok(Self::Javascript(
                            Box::new(javascript::Function::parse_emit(value, context)?),
                        )),
                        "$let" => Ok(Self::Let(Box::new(local::Function::parse(value, context)?))),
                        "$function" => Ok(Self::Javascript(Box::new(javascript::Function::parse(
                            value, context,
                        )?))),
                        "$zip" => Ok(Self::Zip(Box::new(zip::Function::parse(value, context)?))),
                        "$sortArray" => Ok(Self::SortArray(Box::new(sort_array::Function::parse(
                            value, context,
                        )?))),
                        "$map" | "$filter" | "$reduce" => Ok(Self::Iteration(Box::new(
                            iteration::Function::parse(operator, value, context)?,
                        ))),
                        "$firstN" | "$lastN" | "$minN" | "$maxN" => Ok(Self::Bounded(Box::new(
                            bounded::Function::parse(operator, value, context)?,
                        ))),
                        "$sum" | "$avg" | "$min" | "$max" | "$stdDevPop" | "$stdDevSamp"
                        | "$mergeObjects" => Ok(Self::Accumulator(accumulators::Function::parse(
                            operator, value, context,
                        )?)),
                        "$bitAnd" | "$bitOr" | "$bitXor" | "$bitNot" => Ok(Self::Bitwise(
                            bitwise::Function::parse(operator, value, context)?,
                        )),
                        "$concat" | "$split" | "$strcasecmp" | "$toLower" | "$toUpper" => Ok(
                            Self::Strings(strings::Function::parse(operator, value, context)?),
                        ),
                        "$strLenBytes" | "$strLenCP" | "$substr" | "$substrBytes" | "$substrCP"
                        | "$indexOfBytes" | "$indexOfCP" => Ok(Self::StringPositions(
                            string_positions::Function::parse(operator, value, context)?,
                        )),
                        "$trim" | "$ltrim" | "$rtrim" => Ok(Self::Trim(Box::new(
                            trim::Function::parse(operator, value, context)?,
                        ))),
                        "$replaceOne" | "$replaceAll" => Ok(Self::Replace(Box::new(
                            replace::Function::parse(operator, value, context)?,
                        ))),
                        "$regexFind" | "$regexFindAll" | "$regexMatch" => Ok(Self::Regex(
                            Box::new(regex::Function::parse(operator, value, context)?),
                        )),
                        "$concatArrays" | "$reverseArray" | "$range" => Ok(Self::Sequence(
                            sequence::Function::parse(operator, value, context)?,
                        )),
                        "$getField" | "$setField" | "$unsetField" => Ok(Self::FieldFunction(
                            fields::Function::parse(operator, value, context)?,
                        )),
                        "$objectToArray" | "$arrayToObject" => Ok(Self::Conversion(
                            conversion::Function::parse(operator, value, context)?,
                        )),
                        "$dateFromParts" => Ok(Self::DateFromParts(Box::new(
                            date_from_parts::Function::parse(value, context)?,
                        ))),
                        "$dateFromString" => Ok(Self::DateFromString(Box::new(
                            date_from_string::Function::parse(value, context)?,
                        ))),
                        "$dateToString" => Ok(Self::DateToString(Box::new(
                            date_to_string::Function::parse(value, context)?,
                        ))),
                        "$dateAdd" | "$dateSubtract" => Ok(Self::DateArithmetic(Box::new(
                            date_arithmetic::Function::parse(operator, value, context)?,
                        ))),
                        "$dateDiff" => Ok(Self::DateDiff(Box::new(date_diff::Function::parse(
                            value, context,
                        )?))),
                        "$dateTrunc" => Ok(Self::DateTrunc(Box::new(date_trunc::Function::parse(
                            value, context,
                        )?))),
                        "$year" | "$month" | "$dayOfMonth" | "$dayOfWeek" | "$dayOfYear"
                        | "$hour" | "$minute" | "$second" | "$millisecond" | "$week"
                        | "$isoDayOfWeek" | "$isoWeek" | "$isoWeekYear" | "$dateToParts" => {
                            Ok(Self::DateParts(Box::new(date_parts::Function::parse(
                                operator, value, context,
                            )?)))
                        }
                        "$convert" | "$toBool" | "$toInt" | "$toLong" | "$toDouble"
                        | "$toDecimal" | "$toString" | "$toDate" | "$toObjectId" | "$toUUID" => Ok(
                            Self::Cast(Box::new(cast::Function::parse(operator, value, context)?)),
                        ),
                        "$allElementsTrue" | "$anyElementTrue" | "$indexOfArray" => Ok(
                            Self::Lookup(lookup::Function::parse(operator, value, context)?),
                        ),
                        "$setDifference" | "$setEquals" | "$setIntersection" | "$setIsSubset"
                        | "$setUnion" => {
                            Ok(Self::Set(sets::Function::parse(operator, value, context)?))
                        }
                        "$binarySize" | "$bsonSize" | "$tsSecond" | "$tsIncrement" => Ok(
                            Self::Measure(measure::Function::parse(operator, value, context)?),
                        ),
                        "$round" | "$trunc" => Ok(Self::Rounding(rounding::Function::parse(
                            operator, value, context,
                        )?)),
                        "$abs" | "$ceil" | "$floor" | "$sqrt" | "$ln" | "$log10" | "$exp"
                        | "$acos" | "$acosh" | "$asin" | "$asinh" | "$atan" | "$atanh" | "$cos"
                        | "$cosh" | "$sin" | "$sinh" | "$tan" | "$tanh" | "$degreesToRadians"
                        | "$radiansToDegrees" => Ok(Self::UnaryMath(unary_math::Function::parse(
                            operator, value, context,
                        )?)),
                        "$subtract" | "$divide" | "$mod" | "$log" | "$pow" | "$atan2" => {
                            Ok(Self::BinaryMath(binary_math::Function::parse(
                                operator, value, context,
                            )?))
                        }
                        "$add" | "$multiply" => {
                            Ok(Self::Math(math::Function::parse(operator, value, context)?))
                        }
                        "$median" | "$percentile" => Ok(Self::Quantile(Box::new(
                            quantiles::Quantile::parse(value, context, operator == "$median")?,
                        ))),
                        "$arrayElemAt" | "$first" | "$last" | "$size" | "$in" => Ok(
                            Self::ArrayFunction(arrays::Function::parse(operator, value, context)?),
                        ),
                        "$rand" => random::parse(value),
                        "$meta" => random::metadata(
                            value,
                            context.api_strict(),
                            context.proximity(),
                            context.text_score(),
                            context.fusion(),
                        ),
                        "$toHashedIndexKey" => {
                            Ok(Self::HashedIndex(Box::new(Self::parse(value, context)?)))
                        }
                        "$type" | "$isNumber" | "$isArray" => {
                            inspection::parse(operator, value, context)
                        }
                        "$_internalFindAllValuesAtPath" => {
                            distinct_path::Path::parse(value, context)
                        }
                        "$eq" | "$ne" | "$gt" | "$gte" | "$lt" | "$lte" | "$cmp" => {
                            comparison::parse(operator, value, context)
                        }
                        "$and" | "$or" | "$not" | "$cond" | "$ifNull" | "$switch" => Ok(
                            Self::Control(control::Control::parse(operator, value, context)?),
                        ),
                        "$literal" | "$const" => literals::parse(value),
                        "$slice" => {
                            let values = value.as_array().ok_or_else(|| {
                                Error::new(
                                    28667,
                                    "Location28667",
                                    "$slice needs two or three arguments",
                                )
                            })?;
                            if !(2..=3).contains(&values.len()) {
                                return Err(Error::new(
                                    28667,
                                    "Location28667",
                                    "$slice needs two or three arguments",
                                ));
                            }
                            Ok(Self::Slice(
                                values
                                    .iter()
                                    .map(|value| Self::parse(value, context))
                                    .collect::<Result<_>>()?,
                            ))
                        }
                        _ if crate::aggregation_names::expression(operator) => Err(
                            Error::unsupported(format!("expression {operator} is not implemented")),
                        ),
                        _ => Err(Error::new(
                            168,
                            "InvalidPipelineOperator",
                            format!("Unrecognized expression '{operator}'"),
                        )),
                    }
                } else {
                    Ok(Self::Object {
                        fields: document
                            .iter()
                            .map(|(name, value)| {
                                validate_field_name(name)?;
                                Ok((name.clone(), Self::parse(value, context)?))
                            })
                            .collect::<Result<_>>()?,
                        classic: true,
                    })
                }
            }
            _ => literals::parse(value),
        }
    }

    pub fn evaluate(&self, root: &Value, limit: Option<usize>) -> Result<Option<Value>> {
        self.eval(&Scope::new(root), limit)
    }

    fn eval(&self, root: &Scope<'_>, limit: Option<usize>) -> Result<Option<Value>> {
        crate::session_cache::check_interrupt()?;
        let result = match self {
            Self::Let(function) => function.evaluate(root)?,
            Self::Iteration(function) => function.evaluate(root)?,
            Self::Zip(function) => function.evaluate(root)?,
            Self::SortArray(function) => function.evaluate(root)?,
            Self::Javascript(function) => Some(function.evaluate(root)?),
            Self::Variable(id, path) => {
                let value = root.variable(*id)?;
                context::local_variable_path(value.as_ref(), path)
            }
            Self::Bounded(function) => Some(function.evaluate(root)?),
            Self::Accumulator(function) => Some(function.evaluate(root)?),
            Self::Math(function) => Some(function.evaluate(root)?),
            Self::Bitwise(function) => Some(function.evaluate(root)?),
            Self::Measure(function) => Some(function.evaluate(root)?),
            Self::Sequence(function) => function.evaluate(root)?,
            Self::Strings(function) => Some(function.evaluate(root)?),
            Self::StringPositions(function) => Some(function.evaluate(root)?),
            Self::Trim(function) => Some(function.evaluate(root)?),
            Self::Replace(function) => Some(function.evaluate(root)?),
            Self::Regex(function) => {
                let value = function.evaluate(root)?;
                (!value.is_missing()).then_some(value)
            }
            Self::Set(function) => Some(function.evaluate(root)?),
            Self::Lookup(function) => Some(function.evaluate(root)?),
            Self::Conversion(function) => Some(function.evaluate(root)?),
            Self::FieldFunction(function) => function.evaluate(root)?,
            Self::BinaryMath(function) => Some(function.evaluate(root)?),
            Self::UnaryMath(function) => Some(function.evaluate(root)?),
            Self::Cast(function) => function.evaluate(root)?,
            Self::DateParts(function) => Some(function.evaluate(root)?),
            Self::DateFromParts(function) => Some(function.evaluate(root)?),
            Self::DateFromString(function) => Some(function.evaluate(root)?),
            Self::DateToString(function) => Some(function.evaluate(root)?),
            Self::DateArithmetic(function) => Some(function.evaluate(root)?),
            Self::DateDiff(function) => Some(function.evaluate(root)?),
            Self::DateTrunc(function) => Some(function.evaluate(root)?),
            Self::HashedIndex(operand) => Some(hashed_index::evaluate(operand.eval(root, None)?)?),
            Self::Random => Some(random::evaluate()?),
            Self::IndexKey => root.root.index_key().cloned(),
            Self::SortKey => root.root.sort_key().cloned(),
            Self::RecordId => root
                .root
                .record_id()
                .cloned()
                .map(Value::from_bson)
                .transpose()?,
            Self::TextScore => root
                .root
                .text_score()
                .map(|s| Value::from_bson(Bson::Double(s)))
                .transpose()?,
            Self::FusionScore => root
                .root
                .fusion()
                .map(|(s, _)| Value::from_bson(Bson::Double(*s)))
                .transpose()?,
            Self::FusionDetails => root.root.fusion().and_then(|(_, details)| details.clone()),
            Self::GeoDistance => root
                .root
                .proximity()
                .map(|(distance, _)| Value::from_bson(Bson::Double(*distance)))
                .transpose()?,
            Self::GeoPoint => root
                .root
                .proximity()
                .filter(|(_, point)| !point.is_missing())
                .map(|(_, point)| point.clone()),
            Self::RandVal => root
                .root
                .rand_val()
                .map(|v| Value::from_bson(Bson::Double(v)))
                .transpose()?,
            Self::Rounding(function) => Some(function.evaluate(root)?),
            Self::Quantile(quantile) => quantile.evaluate(root)?,
            Self::ArrayFunction(function) => function.evaluate(root)?,
            Self::Inspect(operator, operand) => {
                Some(operator.evaluate(operand.eval(root, None)?.as_ref())?)
            }
            Self::Compare(operator, parts, execution) => {
                let left = parts[0].eval(root, None)?;
                let right = parts[1].eval(root, None)?;
                Some(operator.evaluate(left.as_ref(), right.as_ref(), *execution)?)
            }
            Self::Control(value) => value.evaluate(root)?,
            Self::Constant(value) => Some(value.clone()),
            Self::BoundVariable(value, _) => value.clone(),
            Self::Remove | Self::MissingSearchMetadata(_) => None,
            Self::EmptyGroupRoot => Some(Value::object(Vec::new())),
            Self::UnavailableBuiltin(name) => {
                return Err(Error::new(
                    51144,
                    "Location51144",
                    format!("Builtin variable '$${}' is not available", name.name),
                ))
            }
            Self::DistinctPath(path) => Some(path.evaluate(root.root)?),
            Self::Field(path) => {
                if path.is_empty() {
                    Some(root.root.owned())
                } else {
                    extract(root.root, path)
                }
            }
            Self::Array {
                values: expressions,
                classic,
            } => {
                let mut values = Vec::new();
                let mut bytes = 5usize;
                let mut memory = 0usize;
                let mut ready = if *classic {
                    Vec::new()
                } else {
                    expressions
                        .iter()
                        .rev()
                        .map(|expression| expression.eval(root, limit))
                        .collect::<Result<Vec<_>>>()?
                };
                for expression in expressions {
                    let value = if *classic {
                        expression.eval(root, limit)?
                    } else {
                        ready.pop().unwrap()
                    }
                    .unwrap_or_else(Value::null);
                    memory = memory.saturating_add(value.expression_memory(*classic));
                    if memory > i32::MAX as usize {
                        return Err(Error::new(
                            146,
                            "ExceededMemoryLimit",
                            "array expression exceeds its memory limit",
                        ));
                    }
                    bytes = bytes
                        .saturating_add(value.bytes())
                        .saturating_add(values.len().to_string().len() + 2);
                    check_limit(bytes, limit)?;
                    values.push(value);
                }
                Some(Value::array(values))
            }
            Self::Object {
                fields: expressions,
                classic,
            } => {
                let mut fields = Vec::new();
                let mut layout = crate::expression_value::Layout::default();
                let mut bytes = 5usize;
                let mut memory = 0usize;
                let mut ready = if *classic {
                    Vec::new()
                } else {
                    expressions
                        .iter()
                        .rev()
                        .map(|(_, expression)| expression.eval(root, limit))
                        .collect::<Result<Vec<_>>>()?
                };
                for (name, expression) in expressions {
                    layout.insert(name);
                    let value = if *classic {
                        expression.eval(root, limit)?
                    } else {
                        ready.pop().unwrap()
                    };
                    memory = memory.saturating_add(name.len()).saturating_add(
                        value
                            .as_ref()
                            .map_or(if *classic { 16 } else { 9 }, |value| {
                                value.expression_memory(*classic)
                            }),
                    );
                    if memory > i32::MAX as usize {
                        return Err(Error::new(
                            146,
                            "ExceededMemoryLimit",
                            "object expression exceeds its memory limit",
                        ));
                    }
                    if let Some(value) = value {
                        bytes = bytes
                            .saturating_add(name.len() + 2)
                            .saturating_add(value.bytes());
                        check_limit(bytes, limit)?;
                        fields.push((name.clone(), value));
                    }
                }
                Some(Value::object_with_layout(fields, layout))
            }
            Self::Slice(expressions) => {
                let values = expressions
                    .iter()
                    .map(|expression| expression.eval(root, None))
                    .collect::<Result<Vec<_>>>()?;
                if values
                    .iter()
                    .any(|value| value.as_ref().is_none_or(Value::is_nullish))
                {
                    return Ok(Some(Value::null()));
                }
                let Data::Array(array) = values[0].as_ref().unwrap().data() else {
                    return Err(Error::new(
                        28724,
                        "Location28724",
                        format!(
                            "First argument to $slice must be an array, but is of type: {}",
                            inspection::type_name(values[0].as_ref())
                        ),
                    ));
                };
                let number = |index: usize| {
                    let value = values[index]
                        .as_ref()
                        .unwrap()
                        .scalar()
                        .filter(|value| crate::compare::rank(value) == 10)
                        .ok_or_else(|| {
                            Error::new(
                                if index == 1 { 28725 } else { 28727 },
                                if index == 1 {
                                    "Location28725"
                                } else {
                                    "Location28727"
                                },
                                "$slice argument must be numeric",
                            )
                        })?;
                    crate::key::numeric_integer(value)?
                        .filter(|number| i32::try_from(*number).is_ok())
                        .ok_or_else(|| {
                            Error::new(
                                if index == 1 { 28726 } else { 28728 },
                                if index == 1 {
                                    "Location28726"
                                } else {
                                    "Location28728"
                                },
                                "$slice argument must be a 32-bit integer",
                            )
                        })
                };
                let second = number(1)?;
                let (skip, count) = if values.len() == 2 {
                    if second < 0 {
                        (
                            -(second.unsigned_abs().min(array.len() as u64) as i64),
                            second.unsigned_abs() as usize,
                        )
                    } else {
                        (0, second as usize)
                    }
                } else {
                    let count = number(2)?;
                    if count <= 0 {
                        return Err(Error::new(
                            28729,
                            "Location28729",
                            "$slice count must be positive",
                        ));
                    }
                    (second, count as usize)
                };
                Some(Value::array(slice(array, skip, count)))
            }
        };
        let result = result.filter(|value| !value.is_missing());
        if let Some(value) = &result {
            value.check_size(limit)?;
        }
        Ok(result)
    }
}

fn check_limit(bytes: usize, limit: Option<usize>) -> Result<()> {
    if limit.is_some_and(|limit| bytes > limit) {
        return Err(Error::new(
            10334,
            "BSONObjectTooLarge",
            "expression output exceeds the BSON result limit",
        ));
    }
    Ok(())
}

fn extract(document: &Value, path: &[bson::FieldName]) -> Option<Value> {
    document.cache_field(&path[0]);
    let value = document.get(&path[0])?;
    if path.len() == 1 {
        return Some(value.clone());
    }
    match value.data() {
        Data::Object { .. } => extract(value, &path[1..]),
        Data::Array(values) => Some(Value::array(
            values
                .iter()
                .filter_map(|value| extract(value, &path[1..]))
                .collect(),
        )),
        _ => None,
    }
}

fn expression_path(path: impl AsRef<[u8]>) -> Result<Vec<bson::FieldName>> {
    // Expressions include their variable or implicit CURRENT component in
    // the reference's 200-component FieldPath allowance.
    let mut prefixed = b"CURRENT.".to_vec();
    prefixed.extend_from_slice(path.as_ref());
    let mut parts = field_path(prefixed)?;
    parts.remove(0);
    Ok(parts)
}

pub(crate) fn field_path(path: impl AsRef<[u8]>) -> Result<Vec<bson::FieldName>> {
    let path = path.as_ref();
    if path.is_empty() {
        return Err(Error::new(
            40352,
            "Location40352",
            "FieldPath cannot be constructed with empty string",
        ));
    }
    if path.ends_with(b".") {
        return Err(Error::new(
            40353,
            "Location40353",
            "FieldPath must not end with a '.'.",
        ));
    }
    let parts: Vec<_> = path
        .split(|byte| *byte == b'.')
        .map(bson::FieldName::from)
        .collect();
    if parts.len() > 200 {
        return Err(Error::new(
            15,
            "Overflow",
            "field path exceeds nesting limit",
        ));
    }
    for part in &parts {
        validate_field_name(part)?;
    }
    Ok(parts)
}

fn validate_field_name(part: impl AsRef<[u8]>) -> Result<()> {
    let part = part.as_ref();
    if part.is_empty() {
        return Err(Error::new(
            15998,
            "Location15998",
            "FieldPath field names may not be empty strings.",
        )
        .with_context("Consider using $getField or $setField for a field path with '.' or '$'."));
    }
    if part.starts_with(b"$")
        && !matches!(
            part,
            b"$ref"
                | b"$id"
                | b"$db"
                | b"$sortKey"
                | b"$recordId"
                | b"$searchScore"
                | b"$searchSortValues"
        )
    {
        return Err(Error::from_bytes(
            16410,
            "Location16410",
            [
                b"FieldPath field names may not start with '$', given '".as_slice(),
                part,
                b"'.",
            ]
            .concat(),
        )
        .with_context("Consider using $getField or $setField for a field path with '.' or '$'."));
    }
    if part.contains(&0) {
        return Err(Error::new(
            16411,
            "Location16411",
            "field path component contains NUL",
        ));
    }
    if part.contains(&b'.') {
        return Err(Error::from_bytes(
            16412,
            "Location16412",
            [
                b"FieldPath field names may not contain '.', given '".as_slice(),
                part,
                b"'.",
            ]
            .concat(),
        )
        .with_context("Consider using $getField or $setField for a field path with '.' or '$'."));
    }
    Ok(())
}

pub(crate) fn slice<T: Clone>(values: &[T], skip: i64, limit: usize) -> Vec<T> {
    let start = if skip < 0 {
        values.len().saturating_sub(skip.unsigned_abs() as usize)
    } else {
        (skip as usize).min(values.len())
    };
    values[start..].iter().take(limit).cloned().collect()
}

pub(crate) fn value_size(value: &Bson) -> Result<usize> {
    // Borrow the value while measuring it; never clone a large value just to
    // check whether the next output field fits.
    crate::codec::value_size(value)
        .map_err(|error| Error::new(1, "InternalError", error.to_string()))
}
