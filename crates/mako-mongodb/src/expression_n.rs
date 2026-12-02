//! Bounded first/last/minimum/maximum values from one array expression.
use super::Scope;
use super::{Context, Expression};
use crate::{
    error::Result,
    expression_value::{Data, Value},
    n_accumulator::{self, Values},
    n_selection::Selection,
};
use bson::Bson;

#[derive(Clone, Copy)]
enum Operator {
    First,
    Last,
    Minimum,
    Maximum,
}

#[derive(Clone)]
pub(crate) struct Function {
    operator: Operator,
    pub n: Expression,
    pub input: Expression,
    pub dependency_n: Option<Expression>,
    pub dependency_input: Option<Expression>,
}

impl Function {
    pub(super) fn name(&self) -> &'static str {
        match self.operator {
            Operator::First => "$firstN",
            Operator::Last => "$lastN",
            Operator::Minimum => "$minN",
            Operator::Maximum => "$maxN",
        }
    }

    pub fn parse(operator: &str, operand: &Bson, context: &Context) -> Result<Self> {
        let operator = match operator {
            "$firstN" => Operator::First,
            "$lastN" => Operator::Last,
            "$minN" => Operator::Minimum,
            "$maxN" => Operator::Maximum,
            _ => unreachable!("registered N expression"),
        };
        let (n, input) = n_accumulator::parse(
            operand,
            context,
            matches!(operator, Operator::Minimum | Operator::Maximum),
        )?;
        // The pinned reference caches direct field operands independently of
        // the dependency leaves replaced by match/project rename rewrites.
        let dependency_n = matches!(n, Expression::Field(_)).then(|| n.clone());
        let dependency_input = matches!(input, Expression::Field(_)).then(|| input.clone());
        Ok(Self {
            operator,
            n,
            input,
            dependency_n,
            dependency_input,
        })
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        let n = self.n.eval(root, None)?;
        let capacity = n_accumulator::validate(n.as_ref(), true, false)?;
        let input = self.input.eval(root, None)?;
        let Some(Data::Array(values)) = input.as_ref().map(Value::data) else {
            return Err(n_accumulator::error(
                5788200,
                "N expression input must be an array",
            ));
        };
        if matches!(self.operator, Operator::Minimum | Operator::Maximum) {
            let mut selected =
                Selection::new(capacity, matches!(self.operator, Operator::Maximum), true);
            for value in values {
                selected.add(Some(value.clone()))?;
            }
            selected.value()
        } else {
            let mut selected = Values::new(capacity, matches!(self.operator, Operator::Last));
            for value in values {
                selected.add(Some(value.clone()))?;
            }
            Ok(selected.value())
        }
    }
}
