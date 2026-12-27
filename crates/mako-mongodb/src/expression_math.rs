//! Numeric addition and multiplication with ordered evaluation and constant folding.
use super::Scope;
use super::{Context, Expression};
use crate::{
    arithmetic::{Arithmetic, Total},
    error::Result,
    expression_value::Value,
};
use bson::Bson;

#[derive(Clone)]
pub(crate) struct Function {
    operation: Arithmetic,
    pub operands: Vec<Expression>,
    pub classic: bool,
}

impl Function {
    pub(super) fn name(&self) -> &'static str {
        if matches!(self.operation, Arithmetic::Add) {
            "$add"
        } else {
            "$multiply"
        }
    }

    pub fn parse(operator: &str, value: &Bson, context: &Context) -> Result<Self> {
        let operation = if operator == "$add" {
            Arithmetic::Add
        } else {
            Arithmetic::Multiply
        };
        let values = match value {
            Bson::Array(values) => values.as_slice(),
            value => std::slice::from_ref(value),
        };
        let operands = values
            .iter()
            .map(|value| Expression::parse(value, context))
            .collect::<Result<_>>()?;
        Ok(Self {
            operation,
            operands,
            classic: true,
        })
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
        if self.is_constant() {
            return Ok(self);
        }
        let count = self
            .operands
            .iter()
            .take_while(|operand| matches!(operand, Expression::Constant(_) | Expression::Remove))
            .count();
        // Only the leading constant run can be combined. Numeric promotion,
        // date rounding and early nulls make later reordering observable.
        if count > 1 {
            let trailing = self.operands.split_off(count);
            let folded = Self {
                operation: self.operation,
                operands: std::mem::take(&mut self.operands),
                classic: true,
            }
            .evaluate(&Scope::new(&Value::object(Vec::new())))?;
            self.operands.push(Expression::Constant(folded));
            self.operands.extend(trailing);
        }
        Ok(self)
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        if !self.classic {
            return self.evaluate_group(root);
        }
        let mut total = Total::new(self.operation);
        for operand in &self.operands {
            let value = operand.eval(root, None)?;
            let Some(value) = value.filter(|value| !value.is_nullish()) else {
                return Ok(Value::null());
            };
            let scalar = value.scalar().ok_or_else(|| {
                self.operation
                    .expression_type_error(super::inspection::type_name(Some(&value)))
            })?;
            total.add(scalar)?;
        }
        Value::from_bson(total.value())
    }

    fn evaluate_group(&self, root: &Scope<'_>) -> Result<Value> {
        if self.operands.len() >= 100 {
            return self.evaluate_balanced(&self.operands, root);
        }
        // The newer executor removes unused bindings when a constant null
        // already determines this small-arity expression's result.
        if self.known_missing_initializer() {
            return Ok(Value::null());
        }
        let mut values = Vec::with_capacity(self.operands.len());
        for operand in self.operands.iter().rev() {
            values.push(operand.eval(root, None)?);
        }
        values.reverse();
        if values
            .iter()
            .any(|value| value.as_ref().is_none_or(Value::is_nullish))
        {
            return Ok(Value::null());
        }
        let mut dates = 0;
        for value in &values {
            match value.as_ref().unwrap().scalar() {
                Some(Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)) => (),
                Some(Bson::DateTime(_)) if self.operation == Arithmetic::Add => dates += 1,
                _ => {
                    let (code, name) = if self.operation == Arithmetic::Add {
                        (7157723, "Location7157723")
                    } else {
                        (7157721, "Location7157721")
                    };
                    return Err(crate::error::Error::new(
                        code,
                        name,
                        if self.operation == Arithmetic::Add {
                            "only numbers and dates are allowed in an $add expression"
                        } else {
                            "invalid arithmetic operand"
                        },
                    ));
                }
            }
        }
        if dates > 1 {
            return Err(crate::error::Error::new(
                7157722,
                "Location7157722",
                "only one date allowed in $add",
            ));
        }
        let mut values = values.into_iter().map(Option::unwrap);
        let Some(mut result) = values.next() else {
            return Value::from_bson(Total::new(self.operation).value());
        };
        for value in values {
            result = self.combine(&result, &value)?;
        }
        Ok(result)
    }

    fn evaluate_balanced(&self, operands: &[Expression], root: &Scope<'_>) -> Result<Value> {
        if let [operand] = operands {
            let value = operand.eval(root, None)?;
            let valid = match value.as_ref().and_then(Value::scalar) {
                Some(Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)) => {
                    true
                }
                Some(Bson::DateTime(_)) => self.operation == Arithmetic::Add,
                _ => false,
            };
            if valid {
                return Ok(value.unwrap());
            }
            let (code, name) = if self.operation == Arithmetic::Add {
                (7315401, "Location7315401")
            } else {
                (7315403, "Location7315403")
            };
            return Err(crate::error::Error::new(
                code,
                name,
                "invalid arithmetic operand",
            ));
        }
        let middle = operands.len() / 2;
        let left = self.evaluate_balanced(&operands[..middle], root)?;
        let right = self.evaluate_balanced(&operands[middle..], root)?;
        if matches!(
            (left.scalar(), right.scalar()),
            (Some(Bson::DateTime(_)), Some(Bson::DateTime(_)))
        ) {
            return Err(crate::error::Error::new(
                7315402,
                "Location7315402",
                "only one date allowed in $add",
            ));
        }
        self.combine(&left, &right)
    }

    fn combine(&self, left: &Value, right: &Value) -> Result<Value> {
        if let (Some(Bson::Double(left)), Some(Bson::Double(right))) =
            (left.scalar(), right.scalar())
        {
            if left.is_nan() && right.is_nan() {
                return Value::from_bson(Bson::Double(f64::from_bits(
                    left.to_bits() | (1u64 << 51),
                )));
            }
        }
        let mut total = Total::new(self.operation);
        total.add(left.scalar().unwrap())?;
        total.add(right.scalar().unwrap())?;
        Value::from_bson(total.value())
    }

    pub fn known_missing_initializer(&self) -> bool {
        self.operands.first().is_some_and(|operand| {
            matches!(operand, Expression::Remove)
                || matches!(operand, Expression::Constant(value) if value.is_nullish())
                || matches!(operand, Expression::Replace(function) if function.known_null_result())
                || matches!(operand, Expression::Regex(function) if function.known_null_result())
                || matches!(operand, Expression::UnaryMath(function) if function.known_null_result())
                || matches!(operand, Expression::BinaryMath(function) if function.known_atan2_null_result())
        })
    }
}
