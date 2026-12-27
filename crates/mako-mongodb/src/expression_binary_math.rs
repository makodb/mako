//! Fixed-arity arithmetic shares optimization and group execution boundaries.
use super::Scope;
use super::{Context, Expression};
use crate::{
    arithmetic::Binary,
    error::{Error, Result},
    expression_value::Value,
};
use bson::Bson;

#[derive(Clone)]
pub(crate) struct Function {
    operation: Binary,
    pub operands: Box<[Expression; 2]>,
    pub classic: bool,
}

impl Function {
    pub(super) fn name(&self) -> &'static str {
        match self.operation {
            Binary::Subtract => "$subtract",
            Binary::Divide => "$divide",
            Binary::Modulo => "$mod",
            Binary::Log => "$log",
            Binary::Pow => "$pow",
            Binary::Atan2 => "$atan2",
        }
    }

    pub fn parse(operator: &str, value: &Bson, context: &Context) -> Result<Self> {
        let values = match value {
            Bson::Array(values) => values.as_slice(),
            value => std::slice::from_ref(value),
        };
        let operands = values
            .iter()
            .map(|value| Expression::parse(value, context))
            .collect::<Result<Vec<_>>>()?
            .try_into()
            .map_err(|_| {
                let message = if matches!(operator, "$log" | "$pow" | "$atan2") {
                    format!(
                        "Expression {operator} takes exactly 2 arguments. {} were passed in.",
                        values.len()
                    )
                } else {
                    "arithmetic requires two arguments".into()
                };
                Error::new(16020, "Location16020", message)
            })?;
        Ok(Self {
            operation: match operator {
                "$subtract" => Binary::Subtract,
                "$divide" => Binary::Divide,
                "$mod" => Binary::Modulo,
                "$log" => Binary::Log,
                "$pow" => Binary::Pow,
                "$atan2" => Binary::Atan2,
                _ => unreachable!("binary arithmetic operators are dispatched explicitly"),
            },
            operands: Box::new(operands),
            classic: true,
        })
    }

    pub fn is_constant(&self) -> bool {
        self.operands.iter().all(Expression::is_constant)
    }

    pub fn requires_classic(&self) -> bool {
        self.operation == Binary::Log
    }

    pub fn optimize(mut self, classic: &mut bool) -> Result<Self> {
        let [left, right] = *self.operands;
        self.operands = Box::new([
            left.optimize_tracking(classic)?,
            right.optimize_tracking(classic)?,
        ]);
        Ok(self)
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        if !self.classic && self.known_missing_initializer() {
            return Ok(Value::null());
        }
        if self.classic && self.operation == Binary::Atan2 {
            let Some(left) = self.operands[0]
                .eval(root, None)?
                .filter(|value| !value.is_nullish())
            else {
                return Ok(Value::null());
            };
            let left = self.atan2_number(&left, false)?;
            let Some(right) = self.operands[1]
                .eval(root, None)?
                .filter(|value| !value.is_nullish())
            else {
                return Ok(Value::null());
            };
            let right = self.atan2_number(&right, true)?;
            return Value::from_bson(self.operation.apply(left, right, true)?);
        }
        let (left, right) =
            if self.classic && matches!(self.operation, Binary::Subtract | Binary::Divide) {
                let right = self.operands[1].eval(root, None)?;
                (self.operands[0].eval(root, None)?, right)
            } else {
                let left = self.operands[0].eval(root, None)?;
                (left, self.operands[1].eval(root, None)?)
            };
        let Some(left) = left.filter(|value| !value.is_nullish()) else {
            return Ok(Value::null());
        };
        let Some(right) = right.filter(|value| !value.is_nullish()) else {
            return Ok(Value::null());
        };
        if self.operation == Binary::Atan2 {
            return Value::from_bson(self.operation.apply(
                self.atan2_number(&left, false)?,
                self.atan2_number(&right, true)?,
                self.classic,
            )?);
        }
        let numeric = |value: &Bson| {
            matches!(
                value,
                Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
            )
        };
        if self.operation == Binary::Pow {
            for (value, code, name, operand) in [
                (&left, 28762, "Location28762", "base"),
                (&right, 28763, "Location28763", "exponent"),
            ] {
                if !value.scalar().is_some_and(numeric) {
                    return Err(if self.classic {
                        Error::new(
                            code,
                            name,
                            format!(
                                "$pow's {operand} must be numeric, not {}",
                                super::inspection::type_name(Some(value))
                            ),
                        )
                    } else {
                        Error::new(
                            5154200,
                            "Location5154200",
                            "$pow only supports numeric types",
                        )
                    });
                }
            }
        }
        if self.operation == Binary::Log {
            for (value, code, name, operand) in [
                (&left, 28756, "Location28756", "argument"),
                (&right, 28757, "Location28757", "base"),
            ] {
                if !value.scalar().is_some_and(numeric) {
                    return Err(Error::new(
                        code,
                        name,
                        format!(
                            "$log's {operand} must be numeric, not {}",
                            super::inspection::type_name(Some(value))
                        ),
                    ));
                }
            }
        }
        if let (Some(left), Some(right)) = (left.scalar(), right.scalar()) {
            if (numeric(left) && numeric(right))
                || (self.operation == Binary::Subtract
                    && matches!(left, Bson::DateTime(_))
                    && (numeric(right) || matches!(right, Bson::DateTime(_))))
            {
                return Value::from_bson(self.operation.apply(left, right, self.classic)?);
            }
        }
        let (code, name) = if self.operation == Binary::Modulo {
            if self.classic {
                (16611, "Location16611")
            } else {
                (7157718, "Location7157718")
            }
        } else if self.classic {
            (14, "TypeMismatch")
        } else if self.operation == Binary::Divide {
            (7157719, "Location7157719")
        } else {
            (7157720, "Location7157720")
        };
        let message = if self.operation == Binary::Subtract {
            if self.classic {
                let left_type = if matches!(left.scalar(), Some(Bson::DateTime(_))) {
                    "Date"
                } else {
                    super::inspection::type_name(Some(&left))
                };
                format!(
                    "can't $subtract {} from {left_type}",
                    super::inspection::type_name(Some(&right))
                )
            } else {
                "Only numbers and dates are allowed in an $subtract expression. To subtract a number from a date, the date must be the first argument.".into()
            }
        } else if self.operation == Binary::Divide {
            if self.classic {
                format!(
                    "$divide only supports numeric types, not {} and {}",
                    super::inspection::type_name(Some(&left)),
                    super::inspection::type_name(Some(&right))
                )
            } else {
                "$divide only supports numeric types".into()
            }
        } else {
            "invalid arithmetic operand".into()
        };
        Err(Error::new(code, name, message))
    }

    pub fn known_missing_initializer(&self) -> bool {
        if self.operation == Binary::Atan2 {
            return self.known_atan2_null_result();
        }
        if matches!(self.operation, Binary::Log | Binary::Pow) {
            return false;
        }
        // A literal null eliminates the newer executor's remaining binding.
        // A missing binding, including $$REMOVE, still evaluates its sibling.
        matches!(&self.operands[0], Expression::Constant(value) if value.is_nullish())
            || matches!(&self.operands[0], Expression::Replace(function) if function.known_null_result())
            || matches!(&self.operands[0], Expression::Regex(function) if function.known_null_result())
            || matches!(&self.operands[0], Expression::UnaryMath(function) if function.known_null_result())
    }

    pub fn known_atan2_null_result(&self) -> bool {
        self.operation == Binary::Atan2
            && (super::strings::known_null(&self.operands[0])
                || (matches!(&self.operands[0], Expression::Constant(_))
                    && super::strings::known_null(&self.operands[1])))
    }

    fn atan2_number<'a>(&self, value: &'a Value, second: bool) -> Result<&'a Bson> {
        if let Some(
            number @ (Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)),
        ) = value.scalar()
        {
            return Ok(number);
        }
        Err(if self.classic {
            let (code, name) = if second {
                (51045, "Location51045")
            } else {
                (51044, "Location51044")
            };
            Error::new(
                code,
                name,
                format!(
                    "$atan2 only supports numeric types, not {}",
                    super::inspection::type_name(Some(value))
                ),
            )
        } else {
            Error::new(
                7157801,
                "Location7157801",
                "$atan2 supports only numeric types",
            )
        })
    }
}
