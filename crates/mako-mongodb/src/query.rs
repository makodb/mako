//! Parsed query predicates shared by reads and writes. Parsing visits every
//! branch before execution, including branches that could short-circuit.
use crate::compare::{compare, is_nan, rank};
use crate::error::{Error, Result};
use crate::key::numeric_integer;
use crate::predicate::{Bits, Modulo, Types};
use crate::regex::Regex;
use bson::{Bson, Document};
use std::cmp::Ordering;

pub(crate) struct Query {
    root: Expression,
    pub bytes: usize,
}

pub(crate) struct ElementMatcher {
    condition: Condition,
}

impl ElementMatcher {
    pub fn regex_bytes(&self) -> usize {
        self.condition.regex_bytes()
    }

    pub fn parse(document: &Document) -> Result<Self> {
        let expression = bson::doc! { "$elemMatch": document.clone() };
        let Condition::And(mut conditions) = parse_operators(&expression, 0)? else {
            unreachable!()
        };
        Ok(Self {
            condition: conditions.pop().unwrap(),
        })
    }

    pub fn first<'a>(&self, values: &'a [Bson]) -> Result<Option<&'a Bson>> {
        for value in values {
            if self.condition.matches_element(value)? {
                return Ok(Some(value));
            }
        }
        Ok(None)
    }
}

enum Expression {
    And(Vec<Expression>),
    Or(Vec<Expression>),
    Nor(Vec<Expression>),
    Field(Vec<String>, Condition),
}

enum Condition {
    And(Vec<Condition>),
    Not(Box<Condition>),
    Compare(Comparison, Bson),
    In(Vec<Condition>),
    Regex(Box<Regex>),
    Exists,
    Types(Types),
    Modulo(Modulo),
    Bits(Bits),
    Size(usize),
    ElemObject(Box<Expression>),
    ElemValue(Box<Condition>),
    Never,
}

#[derive(Clone, Copy)]
enum Comparison {
    Eq,
    Lt,
    Lte,
    Gt,
    Gte,
}

impl Query {
    pub fn parse(document: &Document) -> Result<Self> {
        let root = parse_expression(document, 0)?;
        let bytes = bson::to_vec(document)
            .map_err(|error| Error::bad_value(error.to_string()))?
            .len()
            .saturating_add(root.regex_bytes());
        Ok(Self { root, bytes })
    }

    pub fn matches(&self, document: &Document) -> Result<bool> {
        self.root.matches(document)
    }

    pub fn point_id(&self) -> Option<&Bson> {
        let Expression::And(expressions) = &self.root else {
            return None;
        };
        let [Expression::Field(path, condition)] = expressions.as_slice() else {
            return None;
        };
        if path.as_slice() != ["_id"] {
            return None;
        }
        let condition = match condition {
            Condition::And(conditions) if conditions.len() == 1 => &conditions[0],
            condition => condition,
        };
        match condition {
            Condition::Compare(Comparison::Eq, value) => Some(value),
            _ => None,
        }
    }
}

fn depth_limit(depth: usize) -> Result<()> {
    if depth > 128 {
        return Err(Error::bad_value("query nesting exceeds the decoder limit"));
    }
    Ok(())
}

fn parse_expression(document: &Document, depth: usize) -> Result<Expression> {
    depth_limit(depth)?;
    let mut expressions = Vec::new();
    for (name, value) in document {
        if name.starts_with('$') {
            match name.as_str() {
                "$and" | "$or" | "$nor" => {
                    let clauses = value
                        .as_array()
                        .filter(|values| !values.is_empty())
                        .ok_or_else(|| {
                            Error::bad_value(format!("{name} must be a nonempty array"))
                        })?;
                    let children = clauses
                        .iter()
                        .map(|clause| {
                            parse_expression(
                                clause.as_document().ok_or_else(|| {
                                    Error::bad_value("logical clauses must be objects")
                                })?,
                                depth + 1,
                            )
                        })
                        .collect::<Result<Vec<_>>>()?;
                    expressions.push(match name.as_str() {
                        "$and" => Expression::And(children),
                        "$or" => Expression::Or(children),
                        _ => Expression::Nor(children),
                    });
                }
                "$comment" => (),
                "$expr" | "$where" | "$text" | "$jsonSchema" => {
                    return Err(Error::unsupported(format!(
                        "query operator {name} is not implemented"
                    )))
                }
                _ => {
                    return Err(Error::bad_value(format!(
                        "unknown top level operator: {name}"
                    )))
                }
            }
        } else {
            let path: Vec<_> = name.split('.').map(str::to_owned).collect();
            depth_limit(path.len())?;
            expressions.push(Expression::Field(path, parse_condition(value, depth + 1)?));
        }
    }
    Ok(Expression::And(expressions))
}

fn is_expression(document: &Document) -> bool {
    !(document.contains_key("$ref") && document.contains_key("$id"))
        && document
            .keys()
            .next()
            .is_some_and(|key| key.starts_with('$'))
}

fn parse_condition(value: &Bson, depth: usize) -> Result<Condition> {
    depth_limit(depth)?;
    if let Bson::Document(document) = value {
        if is_expression(document) {
            return parse_operators(document, depth);
        }
    }
    if let Bson::RegularExpression(regex) = value {
        return Ok(Condition::Regex(Box::new(Regex::new(
            &regex.pattern,
            &regex.options,
        )?)));
    }
    Ok(Condition::Compare(Comparison::Eq, value.clone()))
}

fn parse_operators(document: &Document, depth: usize) -> Result<Condition> {
    depth_limit(depth)?;
    let mut conditions = Vec::new();
    for (operator, value) in document {
        if matches!(value, Bson::RegularExpression(_))
            && matches!(operator.as_str(), "$lt" | "$lte" | "$gt" | "$gte" | "$ne")
        {
            return Err(Error::bad_value(
                "regular expression is not allowed with this comparison operator",
            ));
        }
        let condition = match operator.as_str() {
            "$eq" => Condition::Compare(Comparison::Eq, value.clone()),
            "$lt" => Condition::Compare(Comparison::Lt, value.clone()),
            "$lte" => Condition::Compare(Comparison::Lte, value.clone()),
            "$gt" => Condition::Compare(Comparison::Gt, value.clone()),
            "$gte" => Condition::Compare(Comparison::Gte, value.clone()),
            "$ne" => Condition::Not(Box::new(Condition::Compare(Comparison::Eq, value.clone()))),
            "$in" | "$nin" | "$all" => {
                let values = value
                    .as_array()
                    .ok_or_else(|| Error::bad_value(format!("{operator} needs an array")))?;
                if operator == "$all" {
                    let element_matches = values
                        .iter()
                        .filter(|value| {
                            value
                                .as_document()
                                .is_some_and(|document| document.contains_key("$elemMatch"))
                        })
                        .count();
                    if element_matches != 0 && element_matches != values.len() {
                        return Err(Error::bad_value(
                            "$all cannot mix $elemMatch clauses and literal values",
                        ));
                    }
                }
                let mut items = Vec::new();
                for item in values {
                    if item.as_document().is_some_and(is_expression) {
                        if operator == "$all"
                            && item.as_document().unwrap().len() == 1
                            && item.as_document().unwrap().contains_key("$elemMatch")
                        {
                            items.push(parse_condition(item, depth + 1)?);
                        } else {
                            return Err(Error::bad_value(
                                "cannot nest query operators in this array",
                            ));
                        }
                    } else {
                        items.push(parse_condition(item, depth + 1)?);
                    }
                }
                if operator == "$all" {
                    if items.is_empty() {
                        Condition::Never
                    } else {
                        Condition::And(items)
                    }
                } else {
                    let included = Condition::In(items);
                    if operator == "$nin" {
                        Condition::Not(Box::new(included))
                    } else {
                        included
                    }
                }
            }
            "$exists" => {
                let truthy = match value {
                    Bson::Boolean(value) => *value,
                    Bson::Null | Bson::Undefined => false,
                    value if rank(value) == 10 => {
                        compare(value, &Bson::Int32(0))? != Ordering::Equal
                    }
                    _ => true,
                };
                if truthy {
                    Condition::Exists
                } else {
                    Condition::Not(Box::new(Condition::Exists))
                }
            }
            "$not" => {
                if let Bson::RegularExpression(_) = value {
                    conditions.push(Condition::Not(Box::new(parse_condition(value, depth + 1)?)));
                    continue;
                }
                let operators = value
                    .as_document()
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| Error::bad_value("$not needs a nonempty operator object"))?;
                Condition::Not(Box::new(parse_operators(operators, depth + 1)?))
            }
            "$size" => {
                let number = numeric_integer(value)?
                    .filter(|value| (0..=i64::from(i32::MAX)).contains(value))
                    .ok_or_else(|| Error::bad_value("$size needs a nonnegative 32-bit integer"))?;
                Condition::Size(
                    usize::try_from(number)
                        .map_err(|_| Error::bad_value("$size needs a nonnegative integer"))?,
                )
            }
            "$elemMatch" => {
                let expression = value
                    .as_document()
                    .ok_or_else(|| Error::bad_value("$elemMatch needs an object"))?;
                if is_expression(expression)
                    && !expression
                        .keys()
                        .next()
                        .is_some_and(|name| matches!(name.as_str(), "$and" | "$or" | "$nor"))
                {
                    Condition::ElemValue(Box::new(parse_operators(expression, depth + 1)?))
                } else {
                    Condition::ElemObject(Box::new(parse_expression(expression, depth + 1)?))
                }
            }
            "$type" => Condition::Types(Types::parse(value)?),
            "$mod" => Condition::Modulo(Modulo::parse(value)?),
            "$bitsAllSet" | "$bitsAllClear" | "$bitsAnySet" | "$bitsAnyClear" => {
                Condition::Bits(Bits::parse(operator, value)?)
            }
            "$regex" => Condition::Regex(Box::new(Regex::parse(document)?)),
            "$options" => {
                if !document.contains_key("$regex") {
                    return Err(Error::bad_value("$options needs a $regex"));
                }
                continue;
            }
            "$geoWithin" | "$geoIntersects" | "$near" | "$nearSphere" => {
                return Err(Error::unsupported(format!(
                    "query operator {operator} is not implemented"
                )))
            }
            _ => return Err(Error::bad_value(format!("unknown operator: {operator}"))),
        };
        conditions.push(condition);
    }
    Ok(Condition::And(conditions))
}

impl Expression {
    fn regex_bytes(&self) -> usize {
        match self {
            Self::And(children) | Self::Or(children) | Self::Nor(children) => {
                children.iter().fold(0usize, |total, child| {
                    total.saturating_add(child.regex_bytes())
                })
            }
            Self::Field(_, condition) => condition.regex_bytes(),
        }
    }

    fn matches(&self, document: &Document) -> Result<bool> {
        match self {
            Self::And(children) => {
                for child in children {
                    if !child.matches(document)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Self::Or(children) | Self::Nor(children) => {
                let negate = matches!(self, Self::Nor(_));
                for child in children {
                    if child.matches(document)? {
                        return Ok(!negate);
                    }
                }
                Ok(negate)
            }
            Self::Field(path, condition) => condition.matches_path(document, path),
        }
    }
}

impl Condition {
    fn regex_bytes(&self) -> usize {
        match self {
            Self::Regex(regex) => regex.extra_bytes(),
            Self::In(children) | Self::And(children) => {
                children.iter().fold(0usize, |total, child| {
                    total.saturating_add(child.regex_bytes())
                })
            }
            Self::Not(condition) | Self::ElemValue(condition) => condition.regex_bytes(),
            Self::ElemObject(expression) => expression.regex_bytes(),
            _ => 0,
        }
    }

    fn matches_path(&self, document: &Document, path: &[String]) -> Result<bool> {
        match self {
            Self::And(conditions) => {
                for condition in conditions {
                    if !condition.matches_path(document, path)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Self::Not(condition) => Ok(!condition.matches_path(document, path)?),
            _ => visit_document(document, path, &mut |value, expand| {
                self.matches_leaf(value, expand)
            }),
        }
    }

    fn matches_leaf(&self, value: Option<&Bson>, expand: bool) -> Result<bool> {
        if self.matches_single(value)? {
            return Ok(true);
        }
        if expand
            && matches!(
                self,
                Self::Compare(..)
                    | Self::In(_)
                    | Self::Regex(_)
                    | Self::Types(_)
                    | Self::Modulo(_)
                    | Self::Bits(_)
            )
        {
            if let Some(Bson::Array(values)) = value {
                for value in values {
                    if self.matches_single(Some(value))? {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    fn matches_single(&self, value: Option<&Bson>) -> Result<bool> {
        match self {
            Self::Compare(operator, operand) => compare_predicate(value, *operator, operand),
            Self::In(operands) => {
                for operand in operands {
                    if operand.matches_single(value)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Self::Exists => Ok(value.is_some()),
            Self::Regex(regex) => match value {
                Some(value) => regex.matches(value),
                None => Ok(false),
            },
            Self::Types(types) => Ok(value.is_some_and(|value| types.matches(value))),
            Self::Modulo(modulo) => match value {
                Some(value) => modulo.matches(value),
                None => Ok(false),
            },
            Self::Bits(bits) => match value {
                Some(value) => bits.matches(value),
                None => Ok(false),
            },
            Self::Size(size) => {
                Ok(matches!(value, Some(Bson::Array(values)) if values.len() == *size))
            }
            Self::Never => Ok(false),
            Self::And(conditions) => {
                for condition in conditions {
                    if !condition.matches_single(value)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Self::Not(condition) => Ok(!condition.matches_single(value)?),
            Self::ElemValue(_) | Self::ElemObject(_) => {
                if let Some(Bson::Array(values)) = value {
                    for value in values {
                        if self.matches_element(value)? {
                            return Ok(true);
                        }
                    }
                }
                Ok(false)
            }
        }
    }

    fn matches_element(&self, value: &Bson) -> Result<bool> {
        match self {
            Self::ElemValue(condition) => condition.matches_single(Some(value)),
            Self::ElemObject(expression) => match value {
                Bson::Document(document) => expression.matches(document),
                Bson::Array(values) => {
                    let document = values
                        .iter()
                        .enumerate()
                        .map(|(i, v)| (i.to_string(), v.clone()))
                        .collect();
                    expression.matches(&document)
                }
                _ => Ok(false),
            },
            _ => unreachable!(),
        }
    }
}

fn compare_predicate(value: Option<&Bson>, operator: Comparison, operand: &Bson) -> Result<bool> {
    let missing = Bson::Null;
    let value = value.unwrap_or(&missing);
    if rank(value) != rank(operand) && !matches!(operand, Bson::MinKey | Bson::MaxKey) {
        return Ok(false);
    }
    if rank(operand) == 10 && (is_nan(value) || is_nan(operand)) {
        return Ok(is_nan(value)
            && is_nan(operand)
            && matches!(operator, Comparison::Eq | Comparison::Lte | Comparison::Gte));
    }
    let order = compare(value, operand)?;
    Ok(match operator {
        Comparison::Eq => order == Ordering::Equal,
        Comparison::Lt => order == Ordering::Less,
        Comparison::Lte => order != Ordering::Greater,
        Comparison::Gt => order == Ordering::Greater,
        Comparison::Gte => order != Ordering::Less,
    })
}

fn visit_document(
    document: &Document,
    path: &[String],
    visitor: &mut impl FnMut(Option<&Bson>, bool) -> Result<bool>,
) -> Result<bool> {
    let Some(value) = document.get(&path[0]) else {
        return visitor(None, false);
    };
    if path.len() == 1 {
        visitor(Some(value), true)
    } else {
        visit_value(value, &path[1..], visitor)
    }
}

fn visit_value(
    value: &Bson,
    path: &[String],
    visitor: &mut impl FnMut(Option<&Bson>, bool) -> Result<bool>,
) -> Result<bool> {
    match value {
        Bson::Document(document) => visit_document(document, path, visitor),
        Bson::Array(values) => {
            let index = path[0]
                .parse::<usize>()
                .ok()
                .filter(|index| index.to_string() == path[0]);
            for (position, value) in values.iter().enumerate() {
                if let Bson::Document(document) = value {
                    if visit_document(document, path, visitor)? {
                        return Ok(true);
                    }
                }
                if index == Some(position) {
                    if path.len() == 1 {
                        if visitor(Some(value), false)? {
                            return Ok(true);
                        }
                    } else if matches!(value, Bson::Document(_) | Bson::Array(_))
                        && visit_value(value, &path[1..], visitor)?
                    {
                        return Ok(true);
                    }
                }
            }
            Ok(false)
        }
        _ => visitor(None, false),
    }
}
