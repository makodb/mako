//! Exact document-local quantiles. Arrays contribute only numeric direct members.
use super::Scope;
use super::{Context, Expression};
use crate::{
    error::Result,
    expression_value::{Data, Value},
    quantile::numeric,
    selection_order::{compatibility_select, compatibility_sort},
};
use bson::Bson;

#[derive(Clone)]
pub(crate) struct Quantile {
    pub input: Expression,
    pub dependency_input: Option<Expression>,
    pub(super) probabilities: Vec<f64>,
    pub(super) median: bool,
}

impl Quantile {
    pub fn parse(operand: &Bson, context: &Context, median: bool) -> Result<Self> {
        let (input, probabilities) = crate::quantile::parse(operand, context, median, true)?;
        // In the pinned reference, rewriting a direct field operand replaces
        // its dependency node while evaluation retains the original operand.
        // Nested expressions share their rewritten children instead.
        let dependency_input = matches!(input, Expression::Field(_)).then(|| input.clone());
        Ok(Self {
            input,
            dependency_input,
            probabilities,
            median,
        })
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Option<Value>> {
        let input = self.input.eval(root, None)?;
        if let Some(number) = input.as_ref().and_then(Value::scalar).and_then(numeric) {
            let value = Value::from_bson(Bson::Double(number))?;
            return Ok(Some(if self.median {
                value
            } else {
                Value::array(vec![value; self.probabilities.len()])
            }));
        }
        let mut finite = Vec::new();
        let (mut negative, mut positive) = (0usize, 0usize);
        let mut append = |value: &Value| {
            if let Some(number) = value.scalar().and_then(numeric) {
                if number == f64::NEG_INFINITY {
                    negative += 1;
                } else if number == f64::INFINITY {
                    positive += 1;
                } else if !number.is_nan() {
                    finite.push(number);
                }
            }
        };
        if let Some(input) = &input {
            if let Data::Array(values) = input.data() {
                for value in values {
                    append(value);
                }
            } else {
                append(input);
            }
        }
        let compare = |left: &f64, right: &f64| Ok(left.partial_cmp(right).unwrap());
        // Each input starts a new selector. Even ordered inputs participate in
        // its tie permutations; requested probabilities are processed in order.
        let ordered = self.probabilities.len() > 20;
        if ordered {
            compatibility_sort(&mut finite, &compare)?;
        }
        let total = finite.len() + negative + positive;
        let mut result = Vec::with_capacity(self.probabilities.len());
        for p in &self.probabilities {
            let value = if total == 0 {
                Bson::Null
            } else {
                let rank = ((*p * total as f64).ceil() as usize).saturating_sub(1);
                let number = if rank < negative {
                    f64::NEG_INFINITY
                } else if rank >= negative + finite.len() {
                    f64::INFINITY
                } else {
                    let rank = rank - negative;
                    if !ordered {
                        compatibility_select(&mut finite, rank, &compare)?;
                    }
                    finite[rank]
                };
                Bson::Double(number)
            };
            result.push(Value::from_bson(value)?);
        }
        Ok(Some(if self.median {
            result.remove(0)
        } else {
            Value::array(result)
        }))
    }
}
