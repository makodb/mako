//! Single-argument numeric expressions retain group-specific error codes.
use super::Scope;
use super::{Context, Expression};
use crate::{
    arithmetic::Unary,
    error::{Error, Result},
    expression_value::Value,
};
use bson::Bson;

#[derive(Clone)]
pub(crate) struct Function {
    operation: Unary,
    pub operand: Box<Expression>,
    pub classic: bool,
}

impl Function {
    pub(super) fn name(&self) -> &'static str {
        match self.operation {
            Unary::Abs => "$abs",
            Unary::Ceil => "$ceil",
            Unary::Floor => "$floor",
        }
    }

    pub fn parse(operator: &str, value: &Bson, context: &Context) -> Result<Self> {
        let values = match value {
            Bson::Array(values) => values.as_slice(),
            value => std::slice::from_ref(value),
        };
        let [operand]: [Expression; 1] = values
            .iter()
            .map(|value| Expression::parse(value, context))
            .collect::<Result<Vec<_>>>()?
            .try_into()
            .map_err(|_| Error::new(16020, "Location16020", "arithmetic requires one argument"))?;
        Ok(Self {
            operation: match operator {
                "$abs" => Unary::Abs,
                "$ceil" => Unary::Ceil,
                "$floor" => Unary::Floor,
                _ => unreachable!("unary arithmetic operators are dispatched explicitly"),
            },
            operand: Box::new(operand),
            classic: true,
        })
    }

    pub fn optimize(mut self, classic: &mut bool) -> Result<Self> {
        self.operand = Box::new(self.operand.optimize_tracking(classic)?);
        Ok(self)
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        let Some(value) = self
            .operand
            .eval(root, None)?
            .filter(|value| !value.is_nullish())
        else {
            return Ok(Value::null());
        };
        if let Some(
            value @ (Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)),
        ) = value.scalar()
        {
            return Value::from_bson(self.operation.apply(value, self.classic)?);
        }
        let (code, name) = if self.classic {
            (28765, "Location28765")
        } else {
            match self.operation {
                Unary::Abs => (7157700, "Location7157700"),
                Unary::Ceil => (7157702, "Location7157702"),
                Unary::Floor => (7157703, "Location7157703"),
            }
        };
        Err(Error::new(
            code,
            name,
            "arithmetic requires a numeric argument",
        ))
    }
}
