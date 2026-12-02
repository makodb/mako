//! Nesting consumed when a planner serializes optimized expression trees.
//! Constants keep shared storage; measuring never expands their logical BSON.
use super::{arrays::Function, control::Control, Expression};
use crate::error::{Error, Result};
use std::collections::HashMap;

impl Expression {
    pub fn validate_serialization_depth(&self, enclosing: usize) -> Result<()> {
        check(
            self.serialized_depth(&mut HashMap::new())
                .saturating_add(enclosing),
        )
    }

    pub fn validate_native_constants(&mut self) -> Result<()> {
        let mut result = Ok(());
        let mut depths = HashMap::new();
        self.visit_if(&mut |expression| {
            if result.is_err() {
                return false;
            }
            if let Self::Constant(value) = expression {
                let depth = *depths
                    .entry(value.identity())
                    .or_insert_with(|| value.serialization_depth());
                // Native lowering converts each constant through a BSON field.
                result = check(depth.saturating_add(1));
            }
            true
        });
        result
    }

    fn serialized_depth(&self, constants: &mut HashMap<usize, usize>) -> usize {
        let mut child = |expression: &Self| expression.serialized_depth(constants);
        match self {
            Self::Constant(value) => {
                if value.is_missing() {
                    0 // Missing constants serialize as a variable reference.
                } else {
                    constants
                        .entry(value.identity())
                        .or_insert_with(|| value.serialization_depth())
                        .saturating_add(1)
                }
            }
            Self::Field(_)
            | Self::BoundVariable(_)
            | Self::Variable(_, _)
            | Self::Remove
            | Self::MissingSearchMetadata
            | Self::UnavailableBuiltin(_)
            | Self::EmptyGroupRoot => 0,
            Self::Array { values, .. } => values
                .iter()
                .map(child)
                .max()
                .unwrap_or(0)
                .saturating_add(1),
            Self::Object { fields, .. } => {
                if fields.is_empty() {
                    2
                } else {
                    fields
                        .iter()
                        .map(|(_, value)| child(value))
                        .max()
                        .unwrap()
                        .saturating_add(1)
                }
            }
            Self::Slice(values) => nary(values, constants),
            Self::Compare(_, values, _) => nary(values.as_slice(), constants),
            Self::Inspect(_, value) => child(value).saturating_add(2),
            Self::ArrayFunction(function) => match function {
                Function::At(values) | Function::In(values) => nary(values.as_slice(), constants),
                Function::First(value) | Function::Last(value) | Function::Size(value) => {
                    child(value).saturating_add(2)
                }
            },
            Self::Accumulator(function) => nary(&function.operands, constants),
            Self::Math(function) => nary(&function.operands, constants),
            Self::Bitwise(function) => nary(&function.operands, constants),
            Self::BinaryMath(function) => nary(function.operands.as_slice(), constants),
            Self::Rounding(function) => nary(&function.operands, constants),
            Self::Sequence(function) => nary(&function.operands, constants),
            Self::Set(function) => nary(&function.operands, constants),
            Self::Lookup(function) => nary(&function.operands, constants),
            Self::UnaryMath(function) => child(&function.operand).saturating_add(2),
            Self::Conversion(function) => child(&function.operand).saturating_add(2),
            Self::Measure(function) => child(&function.operand).saturating_add(2),
            Self::SortArray(function) => child(&function.input).saturating_add(2),
            Self::FieldFunction(function) => {
                let depth = child(&function.field).max(child(&function.input));
                depth
                    .max(
                        function
                            .value
                            .as_ref()
                            .map(|value| child(value))
                            .unwrap_or(0),
                    )
                    .saturating_add(2)
            }
            Self::Bounded(function) => child(
                function
                    .dependency_input
                    .as_ref()
                    .unwrap_or(&function.input),
            )
            .max(child(function.dependency_n.as_ref().unwrap_or(&function.n)))
            .saturating_add(2),
            Self::Quantile(function) => child(
                function
                    .dependency_input
                    .as_ref()
                    .unwrap_or(&function.input),
            )
            .saturating_add(2),
            Self::Let(function) => {
                let bindings = function
                    .bindings
                    .iter()
                    .map(|(_, value)| child(value))
                    .max()
                    .unwrap_or(0)
                    .saturating_add(3);
                bindings.max(child(&function.body).saturating_add(2))
            }
            Self::Iteration(function) => {
                let depth = child(&function.input).max(child(&function.body));
                let depth = depth.max(
                    function
                        .initial
                        .as_ref()
                        .map(|value| child(value))
                        .unwrap_or(0),
                );
                depth
                    .max(
                        function
                            .limit
                            .as_ref()
                            .map(|value| child(value))
                            .unwrap_or(0),
                    )
                    .saturating_add(2)
            }
            Self::Zip(function) => function
                .inputs
                .iter()
                .chain(&function.defaults)
                .map(child)
                .max()
                .unwrap_or(0)
                .saturating_add(3),
            Self::Control(control) => match control {
                Control::Boolean { operands, .. } | Control::IfNull(operands) => {
                    nary(operands, constants)
                }
                Control::Not(value) => child(value).saturating_add(2),
                Control::Cond(values) => nary(values.as_slice(), constants),
                Control::Switch { branches, default } => {
                    let depth = branches
                        .iter()
                        .map(|(case, then)| child(case).max(child(then)))
                        .max()
                        .unwrap_or(0)
                        .saturating_add(4);
                    depth.max(
                        default
                            .as_ref()
                            .map(|value| child(value).saturating_add(2))
                            .unwrap_or(0),
                    )
                }
            },
        }
    }
}

fn nary(values: &[Expression], constants: &mut HashMap<usize, usize>) -> usize {
    values
        .iter()
        .map(|value| value.serialized_depth(constants))
        .max()
        .unwrap_or(0)
        .saturating_add(2)
}

fn check(depth: usize) -> Result<()> {
    if depth > 200 {
        Err(Error::new(
            15,
            "Overflow",
            "planned expression exceeds the BSON nesting limit",
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expression_value::Value;

    #[test]
    fn shared_constants_are_checked_without_expanding_their_bson() {
        let mut value = Value::int32(0);
        for _ in 0..199 {
            value = Value::object(vec![("a".into(), value.clone()), ("b".into(), value)]);
        }
        assert_eq!(value.bytes(), usize::MAX);
        let mut expression = Expression::Constant(value.clone());
        expression.validate_serialization_depth(0).unwrap();
        expression.validate_native_constants().unwrap();
        assert_eq!(
            expression.validate_serialization_depth(1).unwrap_err().code,
            15
        );
        let mut expression = Expression::Constant(Value::object(vec![("a".into(), value)]));
        assert_eq!(expression.validate_native_constants().unwrap_err().code, 15);
    }
}
