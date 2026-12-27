//! Preserve the newer executor's conversion failures for group initializers.
use super::{
    comparison::Operator,
    control::{self, Control},
    inspection, Expression, Scope,
};
use crate::{error::Result, expression_value::Value};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Position {
    Root,
    LetBody,
    Branch,
}

impl Expression {
    /// Numeric conversion can fail before ordinary N validation for a known
    /// nonnumeric result. Conditional branches retain that distinction, while
    /// field reads and runtime containers go through ordinary validation.
    pub fn evaluate_group_initializer(&self, root: &Value) -> Result<(Option<Value>, bool)> {
        self.group_initializer_value(&Scope::new(root), Position::Root)
            .map_err(|failure| {
                if failure.code == 40066 {
                    failure.with_code(7158303, "Location7158303")
                } else {
                    failure
                }
            })
    }

    pub(super) fn group_initializer_value(
        &self,
        root: &Scope<'_>,
        position: Position,
    ) -> Result<(Option<Value>, bool)> {
        if position == Position::Branch
            && self.resolved_constant(root).is_some_and(|value| {
                value.is_some_and(|value| {
                    value.scalar().is_none_or(|v| crate::compare::rank(v) != 10)
                })
            })
        {
            return Ok((self.eval(root, None)?, true));
        }
        match self {
            Self::Let(function) => function.evaluate_initializer(root),
            Self::Control(Control::Cond(parts)) => {
                let chosen = if control::truthy(parts[0].eval(root, None)?.as_ref())? {
                    1
                } else {
                    2
                };
                let branch_position = if parts[0]
                    .resolved_constant(root)
                    .is_some_and(|value| value.is_none())
                    && parts[3 - chosen]
                        .resolved_constant(root)
                        .is_some_and(|value| value.is_none())
                {
                    Position::LetBody
                } else {
                    Position::Branch
                };
                parts[chosen].group_initializer_value(root, branch_position)
            }
            Self::Control(Control::Switch {
                branches, default, ..
            }) => {
                for (case, then) in branches {
                    if control::truthy(case.eval(root, None)?.as_ref())? {
                        return then.group_initializer_value(root, Position::Branch);
                    }
                }
                if let Some(default) = default {
                    let branch_position = if branches.iter().all(|(condition, body)| {
                        condition
                            .resolved_constant(root)
                            .is_some_and(|value| value.is_none())
                            && body
                                .resolved_constant(root)
                                .is_some_and(|value| value.is_none())
                    }) {
                        Position::LetBody
                    } else {
                        Position::Branch
                    };
                    return default.group_initializer_value(root, branch_position);
                }
                self.eval(root, None).map(|value| (value, false))
            }
            Self::Control(Control::IfNull(operands)) => {
                let (first, failure) = operands[0].group_initializer_value(root, Position::Root)?;
                let known = operands[0].known_present_nonnumeric()
                    || operands[0].resolved_constant(root).is_some_and(|value| {
                        value.is_some_and(|value| {
                            !value.is_nullish()
                                && value.scalar().is_none_or(|v| crate::compare::rank(v) != 10)
                        })
                    });
                if first.as_ref().is_some_and(|v| !v.is_nullish()) {
                    return Ok((first, failure || known));
                }
                for (index, operand) in operands.iter().enumerate().skip(1) {
                    let value = operand.eval(root, None)?;
                    if index + 1 == operands.len()
                        || value.as_ref().is_some_and(|v| !v.is_nullish())
                    {
                        return Ok((value, false));
                    }
                }
                unreachable!("ifNull retains at least two operands")
            }
            _ => Ok((
                self.eval(root, None)?,
                self.known_nonnumeric()
                    && !(position == Position::LetBody
                        && (matches!(self, Self::Constant(_))
                            || matches!(self, Self::Inspect(inspection::Operator::IsNumber, input)
                                if input.resolved_constant(root).is_some_and(|value| value.is_none())))),
            )),
        }
    }

    fn resolved_constant(&self, root: &Scope<'_>) -> Option<Option<Value>> {
        match self {
            Self::Constant(value) => Some(Some(value.clone())),
            Self::Remove => Some(None),
            Self::Variable(id, path) if root.is_constant(*id) => root
                .variable(*id)
                .ok()
                .map(|value| super::context::variable_path(value.as_ref(), path)),
            Self::Let(function) => function.constant_result(),
            Self::Control(Control::IfNull(operands)) => {
                let mut last = None;
                for operand in operands {
                    last = operand.resolved_constant(root)?;
                    if last.as_ref().is_some_and(|value| !value.is_nullish()) {
                        break;
                    }
                }
                Some(last)
            }
            _ => None,
        }
    }

    pub(super) fn known_nonnumeric(&self) -> bool {
        match self {
            Self::Constant(value) => value.scalar().is_none_or(|v| crate::compare::rank(v) != 10),
            Self::EmptyGroupRoot => true,
            Self::Math(function) => function.known_missing_initializer(),
            Self::BinaryMath(function) => function.known_missing_initializer(),
            Self::Rounding(function) => function.known_missing_initializer(),
            Self::Sequence(function) => function.known_missing_initializer(),
            Self::Strings(function) => function.known_missing_initializer(),
            Self::StringPositions(function) => function.known_missing_initializer(),
            Self::Trim(function) => function.known_missing_initializer(),
            Self::Regex(function) => function.known_missing_initializer(),
            Self::Set(function) => function.known_missing_initializer(),
            Self::Conversion(function) => function.known_missing_initializer(),
            Self::Inspect(inspection::Operator::IsNumber | inspection::Operator::IsArray, _) => {
                true
            }
            Self::Compare(operator, _, _) => !matches!(operator, Operator::Cmp),
            Self::Control(Control::Boolean { .. } | Control::Not(_)) => true,
            _ => false,
        }
    }

    fn known_present_nonnumeric(&self) -> bool {
        self.known_nonnumeric()
            && !matches!(self, Self::Constant(value) if value.is_nullish())
            && !matches!(self, Self::Conversion(_))
    }
}
