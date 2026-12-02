//! Preserve the newer executor's conversion failures for group initializers.
use super::{
    comparison::Operator,
    control::{self, Control},
    inspection, Expression,
};
use crate::{
    error::{Error, Result},
    expression_value::Value,
};

impl Expression {
    /// Numeric conversion can fail before ordinary N validation for a known
    /// nonnumeric result. Conditional branches retain that distinction, while
    /// field reads and runtime containers go through ordinary validation.
    pub fn evaluate_group_initializer(&self, root: &Value) -> Result<(Option<Value>, bool)> {
        self.group_initializer_value(root).map_err(|failure| {
            if failure.code == 40066 {
                Error::new(7158303, "Location7158303", failure.message)
            } else {
                failure
            }
        })
    }

    fn group_initializer_value(&self, root: &Value) -> Result<(Option<Value>, bool)> {
        match self {
            Self::Control(Control::Cond(parts)) => {
                let chosen = if control::truthy(parts[0].evaluate(root, None)?.as_ref())? {
                    1
                } else {
                    2
                };
                parts[chosen].evaluate_group_initializer(root)
            }
            Self::Control(Control::Switch { branches, default }) => {
                for (case, then) in branches {
                    if control::truthy(case.evaluate(root, None)?.as_ref())? {
                        return then.evaluate_group_initializer(root);
                    }
                }
                if let Some(default) = default {
                    return default.evaluate_group_initializer(root);
                }
                self.evaluate(root, None).map(|value| (value, false))
            }
            Self::Control(Control::IfNull(operands)) if operands[0].known_present_nonnumeric() => {
                operands[0].evaluate_group_initializer(root)
            }
            _ => Ok((self.evaluate(root, None)?, self.known_nonnumeric())),
        }
    }

    fn known_nonnumeric(&self) -> bool {
        match self {
            Self::Constant(value) => value.scalar().is_none_or(|v| crate::compare::rank(v) != 10),
            Self::EmptyGroupRoot => true,
            Self::Math(function) => function.known_missing_initializer(),
            Self::BinaryMath(function) => function.known_missing_initializer(),
            Self::Rounding(function) => function.known_missing_initializer(),
            Self::Sequence(function) => function.known_missing_initializer(),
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
