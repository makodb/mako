//! Single-argument numeric expressions retain group-specific error codes.
use super::Scope;
use super::{Context, Expression};
use crate::{
    arithmetic::{parse_trigonometric, trigonometric_bounded, trigonometric_name, Unary},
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
            Unary::Sqrt => "$sqrt",
            Unary::Ln => "$ln",
            Unary::Log10 => "$log10",
            Unary::Exp => "$exp",
            Unary::Trigonometric(operation) => trigonometric_name(operation),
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
            .map_err(|_| {
                let message = if matches!(operator, "$ln" | "$log10" | "$exp")
                    || parse_trigonometric(operator).is_some()
                {
                    format!(
                        "Expression {operator} takes exactly 1 arguments. {} were passed in.",
                        values.len()
                    )
                } else {
                    "arithmetic requires one argument".into()
                };
                Error::new(16020, "Location16020", message)
            })?;
        Ok(Self {
            operation: match operator {
                "$abs" => Unary::Abs,
                "$ceil" => Unary::Ceil,
                "$floor" => Unary::Floor,
                "$sqrt" => Unary::Sqrt,
                "$ln" => Unary::Ln,
                "$log10" => Unary::Log10,
                "$exp" => Unary::Exp,
                operator => Unary::Trigonometric(
                    parse_trigonometric(operator)
                        .expect("unary arithmetic operators are dispatched explicitly"),
                ),
            },
            operand: Box::new(operand),
            classic: true,
        })
    }

    pub fn optimize(mut self, classic: &mut bool) -> Result<Self> {
        self.operand = Box::new(self.operand.optimize_tracking(classic)?);
        Ok(self)
    }

    pub fn known_null_result(&self) -> bool {
        super::strings::known_null(&self.operand)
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
            if !self.classic && matches!(self.operation, Unary::Ln | Unary::Log10) {
                // Native logarithms return double NaNs before arithmetic and
                // leave signaling decimal NaNs as an absent execution value.
                match value {
                    Bson::Double(number) if number.is_nan() => {
                        return Value::from_bson(value.clone());
                    }
                    Bson::Decimal128(number)
                        if u128::from_le_bytes(number.bytes()) >> 121 & 63 == 63 =>
                    {
                        return Ok(Value::missing());
                    }
                    _ => (),
                }
            }
            return Value::from_bson(self.operation.apply(value, self.classic)?);
        }
        let (code, name) = if self.classic {
            (28765, "Location28765")
        } else {
            match self.operation {
                Unary::Abs => (7157700, "Location7157700"),
                Unary::Ceil => (7157702, "Location7157702"),
                Unary::Floor => (7157703, "Location7157703"),
                Unary::Sqrt => (7157709, "Location7157709"),
                Unary::Ln => (7157705, "Location7157705"),
                Unary::Log10 => (7157707, "Location7157707"),
                Unary::Exp => (7157704, "Location7157704"),
                Unary::Trigonometric(operation) if trigonometric_bounded(operation) => {
                    (7157802, "Location7157802")
                }
                Unary::Trigonometric(_) => (7157800, "Location7157800"),
            }
        };
        let message = if matches!(
            self.operation,
            Unary::Ln | Unary::Log10 | Unary::Exp | Unary::Trigonometric(_)
        ) {
            let mut message = if !self.classic && matches!(self.operation, Unary::Trigonometric(_))
            {
                format!("{} supports only numeric types", self.name())
            } else {
                format!("{} only supports numeric types", self.name())
            };
            if self.classic {
                message.push_str(&format!(
                    ", not {}",
                    super::inspection::type_name(Some(&value))
                ));
            }
            message
        } else {
            "arithmetic requires a numeric argument".into()
        };
        Err(Error::new(code, name, message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(hex: &str) -> bson::Document {
        let bytes: Vec<_> = hex
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        crate::codec::decode(&bytes).unwrap()
    }

    #[test]
    fn square_roots_match_captured_bson_and_bindings() {
        for (index, line) in include_str!("../tests/fixtures/expression_sqrt.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let columns: Vec<_> = line.split('\t').collect();
            let root = Value::from_document(decode(columns[0])).unwrap();
            let result = (|| -> Result<bson::Document> {
                let expression =
                    Expression::parse(decode(columns[1]).get("r").unwrap(), &Context::default())?;
                let mut classic = columns[2] == "aggregate";
                let mut expression = expression.optimize_for_group(&mut classic)?;
                if !classic {
                    expression.validate_native_constants()?;
                }
                expression.configure_group_execution(classic);
                if columns[2] == "group_key" {
                    expression.configure_group_key();
                }
                let value = expression.evaluate(&root, None)?;
                let mut output = bson::Document::new();
                if let Some(value) = value {
                    output.insert("r", value.materialize(crate::MAX_BSON_BYTES)?);
                } else if columns[2] != "aggregate" {
                    output.insert("r", Bson::Null);
                }
                Ok(output)
            })();
            if let Some(code) = columns[3].strip_prefix("error:") {
                assert_eq!(
                    result.as_ref().err().map(|error| error.code),
                    Some(code.parse::<i32>().unwrap()),
                    "fixture {index}: {line}, result {result:?}"
                );
            } else {
                assert_eq!(
                    crate::codec::encode(&result.unwrap()).unwrap(),
                    crate::codec::encode(&decode(columns[3])).unwrap(),
                    "fixture {index}: {line}"
                );
            }
        }
    }
}
