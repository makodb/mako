//! Field dependencies and rewrites for moving aggregation match expressions.
use super::{arrays::Function, control::Control, Expression};
use std::collections::BTreeSet;

#[derive(Default)]
pub(crate) struct Dependencies {
    pub whole: bool,
    pub paths: BTreeSet<Vec<String>>,
}

impl Dependencies {
    pub fn insert(&mut self, path: &[String]) {
        if path.is_empty() {
            self.whole = true;
        } else if !self.paths.iter().any(|parent| path.starts_with(parent)) {
            self.paths.retain(|child| !child.starts_with(path));
            self.paths.insert(path.to_vec());
        }
    }
}

impl Expression {
    pub fn dependencies(&mut self, dependencies: &mut Dependencies) {
        self.visit_fields(false, &mut |path| dependencies.insert(path));
    }

    pub fn rewrite_fields(
        &mut self,
        translate: &impl Fn(&[String]) -> Option<Vec<String>>,
        apply: bool,
    ) -> bool {
        let mut valid = true;
        self.visit_fields(false, &mut |path| {
            if let Some(replacement) = translate(path) {
                if apply {
                    *path = replacement;
                }
            } else {
                valid = false;
            }
        });
        valid
    }

    /// Unnamed newer group keys expose fields separately from their whole
    /// root value. Bind the latter without changing field extraction.
    pub fn bind_empty_group_root(&mut self) {
        self.visit_fields(true, &mut |_| {});
    }

    fn visit_fields(&mut self, empty_root: bool, visitor: &mut impl FnMut(&mut Vec<String>)) {
        match self {
            Self::Field(path) => {
                if empty_root && path.is_empty() {
                    *self = Self::EmptyGroupRoot;
                } else {
                    visitor(path);
                }
            }
            Self::Constant(_)
            | Self::Remove
            | Self::MissingSearchMetadata
            | Self::UnavailableBuiltin(_)
            | Self::EmptyGroupRoot => (),
            Self::Array(values) | Self::Slice(values) => {
                for value in values {
                    value.visit_fields(empty_root, visitor);
                }
            }
            Self::Object(fields) => {
                for (_, value) in fields {
                    value.visit_fields(empty_root, visitor);
                }
            }
            Self::Compare(_, parts) => {
                for part in parts.iter_mut() {
                    part.visit_fields(empty_root, visitor);
                }
            }
            Self::Inspect(_, operand) => operand.visit_fields(empty_root, visitor),
            Self::Accumulator(function) => {
                for operand in &mut function.operands {
                    operand.visit_fields(empty_root, visitor);
                }
            }
            Self::Bounded(function) => {
                function
                    .dependency_n
                    .as_mut()
                    .unwrap_or(&mut function.n)
                    .visit_fields(empty_root, visitor);
                function
                    .dependency_input
                    .as_mut()
                    .unwrap_or(&mut function.input)
                    .visit_fields(empty_root, visitor);
            }
            Self::Quantile(quantile) => quantile
                .dependency_input
                .as_mut()
                .unwrap_or(&mut quantile.input)
                .visit_fields(empty_root, visitor),
            Self::ArrayFunction(function) => match function {
                Function::At(parts) | Function::In(parts) => {
                    for part in parts.iter_mut() {
                        part.visit_fields(empty_root, visitor);
                    }
                }
                Function::First(part) | Function::Last(part) | Function::Size(part) => {
                    part.visit_fields(empty_root, visitor)
                }
            },
            Self::Control(control) => match control {
                Control::Boolean { operands, .. } | Control::IfNull(operands) => {
                    for operand in operands {
                        operand.visit_fields(empty_root, visitor);
                    }
                }
                Control::Not(operand) => operand.visit_fields(empty_root, visitor),
                Control::Cond(parts) => {
                    for part in parts.iter_mut() {
                        part.visit_fields(empty_root, visitor);
                    }
                }
                Control::Switch { branches, default } => {
                    for (case, then) in branches {
                        case.visit_fields(empty_root, visitor);
                        then.visit_fields(empty_root, visitor);
                    }
                    if let Some(default) = default {
                        default.visit_fields(empty_root, visitor);
                    }
                }
            },
        }
    }
}
