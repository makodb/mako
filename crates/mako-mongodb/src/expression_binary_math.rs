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
            .map_err(|_| Error::new(16020, "Location16020", "arithmetic requires two arguments"))?;
        Ok(Self {
            operation: match operator {
                "$subtract" => Binary::Subtract,
                "$divide" => Binary::Divide,
                "$mod" => Binary::Modulo,
                _ => unreachable!("binary arithmetic operators are dispatched explicitly"),
            },
            operands: Box::new(operands),
            classic: true,
        })
    }

    pub fn is_constant(&self) -> bool {
        self.operands.iter().all(Expression::is_constant)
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
        let (left, right) = if self.classic && self.operation != Binary::Modulo {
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
        let numeric = |value: &Bson| {
            matches!(
                value,
                Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
            )
        };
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
        Err(Error::new(code, name, "invalid arithmetic operand"))
    }

    pub fn known_missing_initializer(&self) -> bool {
        // A literal null eliminates the newer executor's remaining binding.
        // A missing binding, including $$REMOVE, still evaluates its sibling.
        matches!(&self.operands[0], Expression::Constant(value) if value.is_nullish())
            || matches!(&self.operands[0], Expression::Replace(function) if function.known_null_result())
            || matches!(&self.operands[0], Expression::Regex(function) if function.known_null_result())
            || matches!(&self.operands[0], Expression::UnaryMath(function) if function.known_null_result())
    }
}
