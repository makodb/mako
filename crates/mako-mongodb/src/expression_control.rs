//! Conditional expressions retain lazy runtime evaluation. Find optimization
//! visits children separately, so an unused constant expression can still fail.
use super::Scope;
use super::{Context, Expression};
use crate::error::{Error, Result};
use crate::expression_value::Value;
use bson::Bson;

#[derive(Clone)]
pub(crate) enum Control {
    Boolean {
        conjunction: bool,
        operands: Vec<Expression>,
        coerce: bool,
    },
    Not(Box<Expression>),
    Cond(Box<[Expression; 3]>),
    IfNull(Vec<Expression>),
    Switch {
        branches: Vec<(Expression, Expression)>,
        default: Option<Box<Expression>>,
        classic: bool,
    },
}

impl Control {
    pub fn parse(operator: &str, value: &Bson, context: &Context) -> Result<Self> {
        if operator == "$switch" {
            return Self::parse_switch(value, context);
        }
        if operator == "$cond" {
            if let Bson::Document(fields) = value {
                let mut parts = [None, None, None];
                for (name, value) in fields {
                    let index = match name.as_str() {
                        Some("if") => 0,
                        Some("then") => 1,
                        Some("else") => 2,
                        _ => return Err(invalid(17083, "unknown $cond option")),
                    };
                    parts[index] = Some(Expression::parse(value, context)?);
                }
                for (index, part) in parts.iter().enumerate() {
                    if part.is_none() {
                        return Err(invalid(17080 + index as i32, "missing $cond option"));
                    }
                }
                return Ok(Self::Cond(Box::new(parts.map(Option::unwrap))));
            }
        }
        let values = match value {
            Bson::Array(values) => values.as_slice(),
            value => std::slice::from_ref(value),
        };
        let mut operands = values
            .iter()
            .map(|value| Expression::parse(value, context))
            .collect::<Result<Vec<_>>>()?;
        Ok(match operator {
            "$and" | "$or" => Self::Boolean {
                conjunction: operator == "$and",
                operands,
                coerce: false,
            },
            "$not" => {
                if operands.len() != 1 {
                    return Err(invalid(16020, "$not requires one argument"));
                }
                Self::Not(Box::new(operands.remove(0)))
            }
            "$cond" => {
                let parts = operands
                    .try_into()
                    .map_err(|_| invalid(16020, "$cond requires three arguments"))?;
                Self::Cond(Box::new(parts))
            }
            "$ifNull" => {
                if operands.len() < 2 {
                    return Err(invalid(1257300, "$ifNull requires at least two arguments"));
                }
                Self::IfNull(operands)
            }
            _ => unreachable!("control expression dispatch is explicit"),
        })
    }

    fn parse_switch(value: &Bson, context: &Context) -> Result<Self> {
        let Bson::Document(fields) = value else {
            return Err(invalid(40060, "$switch requires an object"));
        };
        let mut branches = Vec::new();
        let mut default = None;
        for (name, value) in fields {
            match name.as_str() {
                Some("branches") => {
                    let Bson::Array(values) = value else {
                        return Err(invalid(40061, "$switch branches must be an array"));
                    };
                    for value in values {
                        let Bson::Document(fields) = value else {
                            return Err(invalid(40062, "$switch branch must be an object"));
                        };
                        let (mut case, mut then) = (None, None);
                        for (name, value) in fields {
                            match name.as_str() {
                                Some("case") => case = Some(Expression::parse(value, context)?),
                                Some("then") => then = Some(Expression::parse(value, context)?),
                                _ => return Err(invalid(40063, "unknown $switch branch option")),
                            }
                        }
                        branches.push((
                            case.ok_or_else(|| invalid(40064, "$switch branch requires case"))?,
                            then.ok_or_else(|| invalid(40065, "$switch branch requires then"))?,
                        ));
                    }
                }
                Some("default") => default = Some(Box::new(Expression::parse(value, context)?)),
                _ => return Err(invalid(40067, "unknown $switch option")),
            }
        }
        if branches.is_empty() {
            return Err(invalid(40068, "$switch requires at least one branch"));
        }
        Ok(Self::Switch {
            branches,
            default,
            classic: true,
        })
    }

    pub fn is_constant(&self) -> bool {
        match self {
            Self::Boolean { operands, .. } | Self::IfNull(operands) => {
                operands.iter().all(Expression::is_constant)
            }
            Self::Not(value) => value.is_constant(),
            Self::Cond(parts) => parts.iter().all(Expression::is_constant),
            Self::Switch {
                branches, default, ..
            } => {
                branches
                    .iter()
                    .all(|(case, then)| case.is_constant() && then.is_constant())
                    && default.as_ref().is_none_or(|value| value.is_constant())
            }
        }
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Option<Value>> {
        match self {
            Self::Boolean {
                conjunction,
                operands,
                ..
            } => {
                for operand in operands {
                    if truthy(operand.eval(root, None)?.as_ref())? != *conjunction {
                        return boolean(!conjunction);
                    }
                }
                boolean(*conjunction)
            }
            Self::Not(operand) => boolean(!truthy(operand.eval(root, None)?.as_ref())?),
            Self::Cond(parts) => {
                let index = if truthy(parts[0].eval(root, None)?.as_ref())? {
                    1
                } else {
                    2
                };
                parts[index].eval(root, None)
            }
            Self::IfNull(operands) => {
                for (index, operand) in operands.iter().enumerate() {
                    let value = operand.eval(root, None)?;
                    if index + 1 == operands.len()
                        || value.as_ref().is_some_and(|value| !value.is_nullish())
                    {
                        return Ok(value);
                    }
                }
                unreachable!("$ifNull has at least two operands")
            }
            Self::Switch {
                branches,
                default,
                classic,
            } => {
                for (case, then) in branches {
                    if truthy(case.eval(root, None)?.as_ref())? {
                        return then.eval(root, None);
                    }
                }
                default
                    .as_ref()
                    .ok_or_else(|| invalid(if *classic { 40066 } else { 7158303 }, "$switch could not find a matching branch for an input, and no default was specified."))?
                    .eval(root, None)
            }
        }
    }

    pub fn optimize(self, classic: &mut bool) -> Result<Expression> {
        let value = match self {
            Self::Boolean {
                conjunction,
                operands,
                coerce,
            } => {
                let operands = optimize_all(operands, classic)?;
                let original_count = operands.len();
                let mut retained = Vec::new();
                for operand in operands {
                    if operand.is_constant() {
                        if truthy(operand.evaluate(&Value::object(Vec::new()), None)?.as_ref())?
                            != conjunction
                        {
                            return constant_boolean(!conjunction);
                        }
                    } else {
                        retained.push(operand);
                    }
                }
                // Removing an identity constant from a multi-operand boolean
                // creates a coercion expression that requires classic grouping.
                *classic |= original_count > 1 && retained.len() == 1;
                Self::Boolean {
                    conjunction,
                    coerce: coerce || original_count > 1 && retained.len() == 1,
                    operands: retained,
                }
            }
            Self::Not(operand) => Self::Not(Box::new(operand.optimize_tracking(classic)?)),
            Self::Cond(parts) => {
                let [condition, yes, no] = *parts;
                let condition = condition.optimize_tracking(classic)?;
                let yes = yes.optimize_tracking(classic)?;
                let no = no.optimize_tracking(classic)?;
                if condition.is_constant() {
                    return Ok(
                        if truthy(
                            condition
                                .evaluate(&Value::object(Vec::new()), None)?
                                .as_ref(),
                        )? {
                            yes
                        } else {
                            no
                        },
                    );
                }
                Self::Cond(Box::new([condition, yes, no]))
            }
            Self::IfNull(operands) => {
                let operands = optimize_all(operands, classic)?;
                let mut retained = Vec::new();
                let count = operands.len();
                for (index, operand) in operands.into_iter().enumerate() {
                    if operand.is_constant() {
                        let value = operand.evaluate(&Value::object(Vec::new()), None)?;
                        if value.as_ref().is_some_and(|value| !value.is_nullish()) {
                            retained.push(operand);
                            break;
                        }
                        if index + 1 < count {
                            continue;
                        }
                    }
                    retained.push(operand);
                }
                if retained.len() == 1 {
                    return Ok(retained.remove(0));
                }
                Self::IfNull(retained)
            }
            Self::Switch {
                branches,
                default,
                classic: execution,
            } => {
                // The default is optimized first. Constant false cases discard
                // their result without optimizing it; a true case ends the scan.
                let mut default = default
                    .map(|value| value.optimize_tracking(classic).map(Box::new))
                    .transpose()?;
                let mut retained = Vec::new();
                for (case, then) in branches {
                    let case = case.optimize_tracking(classic)?;
                    if case.is_constant() {
                        if truthy(case.evaluate(&Value::object(Vec::new()), None)?.as_ref())? {
                            default = Some(Box::new(then.optimize_tracking(classic)?));
                            break;
                        }
                    } else {
                        retained.push((case, then.optimize_tracking(classic)?));
                    }
                }
                if retained.is_empty() {
                    return default.map(|value| *value).ok_or_else(|| {
                        invalid(
                            40069,
                            "Cannot execute a switch statement where all the cases evaluate to false without a default",
                        )
                    });
                }
                Self::Switch {
                    branches: retained,
                    default,
                    classic: execution,
                }
            }
        };
        Ok(Expression::Control(value))
    }
}

fn optimize_all(operands: Vec<Expression>, classic: &mut bool) -> Result<Vec<Expression>> {
    operands
        .into_iter()
        .map(|value| value.optimize_tracking(classic))
        .collect()
}

pub(super) fn truthy(value: Option<&Value>) -> Result<bool> {
    Ok(
        match value.filter(|value| !value.is_missing()).map(Value::scalar) {
            None | Some(Some(Bson::Null | Bson::Undefined | Bson::Boolean(false))) => false,
            Some(Some(value)) if crate::compare::rank(value) == 10 => {
                crate::compare::compare(value, &Bson::Int32(0))? != std::cmp::Ordering::Equal
            }
            _ => true,
        },
    )
}

fn boolean(value: bool) -> Result<Option<Value>> {
    Ok(Some(Value::from_bson(Bson::Boolean(value))?))
}

fn constant_boolean(value: bool) -> Result<Expression> {
    Ok(Expression::Constant(Value::from_bson(Bson::Boolean(
        value,
    ))?))
}

fn invalid(code: i32, message: &str) -> Error {
    let name = match code {
        16020 => "Location16020",
        17080 => "Location17080",
        17081 => "Location17081",
        17082 => "Location17082",
        17083 => "Location17083",
        1257300 => "Location1257300",
        40060 => "Location40060",
        40061 => "Location40061",
        40062 => "Location40062",
        40063 => "Location40063",
        40064 => "Location40064",
        40065 => "Location40065",
        40066 => "Location40066",
        7158303 => "Location7158303",
        40067 => "Location40067",
        40068 => "Location40068",
        40069 => "Location40069",
        _ => unreachable!("control expression error codes are explicit"),
    };
    Error::new(code, name, message)
}
