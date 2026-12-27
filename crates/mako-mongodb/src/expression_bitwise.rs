//! Integer bitwise expressions and their associative constant folding.
use super::Scope;
use super::{Context, Expression};
use crate::{
    error::{Error, Result},
    expression_value::Value,
};
use bson::Bson;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operator {
    And,
    Or,
    Xor,
    Not,
}

#[derive(Clone)]
pub(crate) struct Function {
    operator: Operator,
    pub operands: Vec<Expression>,
}

impl Function {
    pub(super) fn name(&self) -> &'static str {
        match self.operator {
            Operator::And => "$bitAnd",
            Operator::Or => "$bitOr",
            Operator::Xor => "$bitXor",
            Operator::Not => "$bitNot",
        }
    }

    pub fn parse(operator: &str, value: &Bson, context: &Context) -> Result<Self> {
        let operator = match operator {
            "$bitAnd" => Operator::And,
            "$bitOr" => Operator::Or,
            "$bitXor" => Operator::Xor,
            "$bitNot" => Operator::Not,
            _ => unreachable!("bitwise operators are dispatched explicitly"),
        };
        let values = match value {
            Bson::Array(values) => values.as_slice(),
            value => std::slice::from_ref(value),
        };
        let operands = values
            .iter()
            .map(|value| Expression::parse(value, context))
            .collect::<Result<Vec<_>>>()?;
        if operator == Operator::Not && operands.len() != 1 {
            return Err(Error::new(
                16020,
                "Location16020",
                "$bitNot requires one argument",
            ));
        }
        Ok(Self { operator, operands })
    }

    pub fn is_constant(&self) -> bool {
        self.operands.iter().all(Expression::is_constant)
    }

    pub fn optimize(mut self, classic: &mut bool) -> Result<Self> {
        self.operands = self
            .operands
            .into_iter()
            .map(|value| value.optimize_tracking(classic))
            .collect::<Result<_>>()?;
        if self.operator == Operator::Not || self.is_constant() {
            return Ok(self);
        }
        let mut pending = std::mem::take(&mut self.operands);
        pending.reverse();
        let mut constants = Vec::new();
        while let Some(operand) = pending.pop() {
            match operand {
                Expression::Constant(_) | Expression::Remove => constants.push(operand),
                Expression::Bitwise(function) if function.operator == self.operator => {
                    pending.extend(function.operands.into_iter().rev());
                }
                operand => self.operands.push(operand),
            }
        }
        // The reference moves constants after dynamic operands and folds that
        // group. Nulls and invalid constant types make this order observable.
        if constants.len() > 1 {
            let value = Self {
                operator: self.operator,
                operands: constants,
            }
            .evaluate(&Scope::new(&Value::object(Vec::new())))?;
            self.operands.push(Expression::Constant(value));
        } else {
            self.operands.extend(constants);
        }
        Ok(self)
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        let mut result = if self.operator == Operator::And {
            -1i64
        } else {
            0i64
        };
        let mut long = false;
        for operand in &self.operands {
            let Some(value) = operand
                .eval(root, None)?
                .filter(|value| !value.is_nullish())
            else {
                return Ok(Value::null());
            };
            let integer = match value.scalar() {
                Some(Bson::Int32(value)) => i64::from(*value),
                Some(Bson::Int64(value)) => {
                    long = true;
                    *value
                }
                value => {
                    if self.operator == Operator::Not
                        && !matches!(value, Some(Bson::Double(_) | Bson::Decimal128(_)))
                    {
                        return Err(Error::new(
                            28765,
                            "Location28765",
                            "$bitNot requires a numeric argument",
                        ));
                    }
                    return Err(Error::new(
                        14,
                        "TypeMismatch",
                        "bitwise expressions require int or long operands",
                    ));
                }
            };
            result = match self.operator {
                Operator::And => result & integer,
                Operator::Or => result | integer,
                Operator::Xor => result ^ integer,
                Operator::Not => !integer,
            };
        }
        Value::from_bson(if long {
            Bson::Int64(result)
        } else {
            Bson::Int32(result as i32)
        })
    }
}
