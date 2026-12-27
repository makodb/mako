//! Field dependencies and rewrites for moving aggregation match expressions.
use super::{arrays::Function, control::Control, Expression};
use std::collections::BTreeSet;

#[derive(Default)]
pub(crate) struct Dependencies {
    pub whole: bool,
    pub random: bool,
    pub geo_point: bool,
    pub record_id: bool,
    pub index_key: bool,
    pub sort_key: bool,
    pub text_score: bool,
    pub paths: BTreeSet<Vec<bson::FieldName>>,
}

impl Dependencies {
    pub fn insert(&mut self, path: &[bson::FieldName]) {
        if path.is_empty() {
            self.whole = true;
        } else if !self.paths.iter().any(|parent| path.starts_with(parent)) {
            self.paths.retain(|child| !child.starts_with(path));
            self.paths.insert(path.to_vec());
        }
    }
}

impl Expression {
    /// Lookup bindings retain their names until folding. Lexically shadowed
    /// variables use local slot IDs and do not count as these bound references.
    pub fn references_bound(&mut self, names: &[bson::FieldName]) -> bool {
        let mut found = false;
        self.visit(&mut |expression| {
            if let Self::BoundVariable(_, reference) = expression {
                found |= names.contains(&reference.name);
            }
        });
        found
    }

    /// Collection-query construction reparses optimized expressions. Constant
    /// operands survive, but the array operators' private lookup caches do not.
    pub fn clear_query_caches(&mut self) {
        self.visit(&mut |expression| match expression {
            Self::Set(function) => function.clear_cache(),
            Self::Lookup(function) => function.clear_cache(),
            _ => (),
        });
    }

    pub fn reparse_constants(&mut self) {
        self.visit(&mut |expression| {
            if let Self::Constant(value) = expression {
                *value = value.reparsed_constant();
            }
        });
    }

    pub fn cache_constant_fields(&mut self) {
        self.visit(&mut |expression| {
            if let Self::Constant(value) = expression {
                value.cache_constant_fields();
            }
        });
    }

    pub fn uses_random(&mut self) -> bool {
        let mut found = false;
        self.visit(&mut |expression| {
            found |= matches!(expression, Self::Random | Self::Javascript(_))
        });
        found
    }

    pub fn dependencies(&mut self, dependencies: &mut Dependencies) {
        self.visit(&mut |expression| match expression {
            Self::Random | Self::Javascript(_) => dependencies.random = true,
            Self::GeoPoint => dependencies.geo_point = true,
            Self::RecordId => dependencies.record_id = true,
            Self::IndexKey => dependencies.index_key = true,
            Self::SortKey => dependencies.sort_key = true,
            Self::TextScore => dependencies.text_score = true,
            _ => (),
        });
        self.visit_fields(false, &mut |path| dependencies.insert(path));
    }

    pub fn rewrite_fields(
        &mut self,
        translate: &impl Fn(&[bson::FieldName]) -> Option<Vec<bson::FieldName>>,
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

    pub fn configure_group_execution(&mut self, classic: bool) {
        self.visit(&mut |expression| match expression {
            Self::Control(Control::Switch {
                classic: execution, ..
            }) => *execution = classic,
            Self::Math(function) => function.classic = classic,
            Self::BinaryMath(function) => function.classic = classic,
            Self::UnaryMath(function) => function.classic = classic,
            Self::Rounding(function) => function.classic = classic,
            Self::Measure(function) => function.classic = classic,
            Self::Sequence(function) => function.classic = classic,
            Self::Strings(function) => function.classic = classic,
            Self::StringPositions(function) => function.classic = classic,
            Self::Trim(function) => function.classic = classic,
            Self::Replace(function) => function.classic = classic,
            Self::Regex(function) => function.classic = classic,
            Self::DateParts(function) => function.classic = classic,
            Self::DateFromParts(function) => function.classic = classic,
            Self::DateFromString(function) => function.classic = classic,
            Self::DateToString(function) => function.classic = classic,
            Self::DateArithmetic(function) => function.classic = classic,
            Self::DateDiff(function) => function.classic = classic,
            Self::DateTrunc(function) => function.classic = classic,
            Self::SortArray(function) => function.classic = classic,
            Self::Set(function) => function.classic = classic,
            Self::Lookup(function) => function.classic = classic,
            Self::Conversion(function) => function.classic = classic,
            Self::Let(function) => function.classic = classic,
            Self::Compare(_, _, execution) => *execution = classic,
            Self::Array {
                classic: execution, ..
            }
            | Self::Object {
                classic: execution, ..
            } => *execution = classic,
            Self::Constant(value) if !classic => *value = value.native_copy(),
            _ => (),
        });
        if !classic {
            self.configure_native_bindings(&std::collections::HashMap::new());
        }
    }

    pub fn configure_group_key(&mut self) {
        self.visit(&mut |expression| {
            if let Self::Rounding(function) = expression {
                function.group_key = true;
            }
            if let Self::Sequence(function) = expression {
                function.group_key = true;
            }
            if let Self::Strings(function) = expression {
                function.group_key = true;
            }
            if let Self::StringPositions(function) = expression {
                function.group_key = true;
            }
            if let Self::Trim(function) = expression {
                function.group_key = true;
            }
            if let Self::Replace(function) = expression {
                function.group_key = true;
            }
            if let Self::Regex(function) = expression {
                function.group_key = true;
            }
            if let Self::DateFromString(function) = expression {
                function.group_key = true;
            }
            if let Self::DateArithmetic(function) = expression {
                function.group_key = true;
            }
            if let Self::Let(function) = expression {
                function.group_key = true;
            }
        });
        self.configure_native_bindings(&std::collections::HashMap::new());
    }

    fn visit_fields(
        &mut self,
        empty_root: bool,
        visitor: &mut impl FnMut(&mut Vec<bson::FieldName>),
    ) {
        self.visit(&mut |expression| {
            if let Self::DistinctPath(path) = expression {
                visitor(&mut path.root);
            } else if let Self::Field(path) = expression {
                if empty_root && path.is_empty() {
                    *expression = Self::EmptyGroupRoot;
                } else {
                    visitor(&mut path.parts);
                }
            }
        });
    }

    fn visit(&mut self, visitor: &mut impl FnMut(&mut Self)) {
        self.visit_if(&mut |expression| {
            visitor(expression);
            true
        });
    }

    pub(super) fn visit_if(&mut self, visitor: &mut impl FnMut(&mut Self) -> bool) {
        if !visitor(self) {
            return;
        }
        match self {
            Self::Field(_)
            | Self::DistinctPath(_)
            | Self::BoundVariable(_, _)
            | Self::Variable(_, _)
            | Self::Constant(_)
            | Self::Remove
            | Self::MissingSearchMetadata(_)
            | Self::UnavailableBuiltin(_)
            | Self::EmptyGroupRoot
            | Self::RandVal
            | Self::GeoDistance
            | Self::TextScore
            | Self::FusionScore
            | Self::FusionDetails
            | Self::RecordId
            | Self::IndexKey
            | Self::SortKey
            | Self::GeoPoint
            | Self::Random => (),
            Self::Array { values, .. } | Self::Slice(values) => {
                for value in values {
                    value.visit_if(visitor);
                }
            }
            Self::Object { fields, .. } => {
                for (_, value) in fields {
                    value.visit_if(visitor);
                }
            }
            Self::Compare(_, parts, _) => {
                for part in parts.iter_mut() {
                    part.visit_if(visitor);
                }
            }
            Self::Inspect(_, operand) | Self::HashedIndex(operand) => operand.visit_if(visitor),
            Self::Accumulator(function) => {
                for operand in &mut function.operands {
                    operand.visit_if(visitor);
                }
            }
            Self::Bitwise(function) => {
                for operand in &mut function.operands {
                    operand.visit_if(visitor);
                }
            }
            Self::Math(function) => {
                for operand in &mut function.operands {
                    operand.visit_if(visitor);
                }
            }
            Self::Let(function) => {
                for (_, value) in &mut function.bindings {
                    value.visit_if(visitor);
                }
                function.body.visit_if(visitor);
            }
            Self::Zip(function) => {
                for child in function.inputs.iter_mut().chain(&mut function.defaults) {
                    child.visit_if(visitor);
                }
            }
            Self::Iteration(function) => {
                function.input.visit_if(visitor);
                if let Some(initial) = &mut function.initial {
                    initial.visit_if(visitor);
                }
                function.body.visit_if(visitor);
                if let Some(limit) = &mut function.limit {
                    limit.visit_if(visitor);
                }
            }
            Self::UnaryMath(function) => function.operand.visit_if(visitor),
            Self::DateFromParts(function) => {
                for child in function.children.iter_mut().flatten() {
                    child.visit_if(visitor);
                }
            }
            Self::DateFromString(function) => {
                for child in function.children.iter_mut().flatten() {
                    child.visit_if(visitor);
                }
            }
            Self::DateToString(function) => {
                for child in function.children.iter_mut().flatten() {
                    child.visit_if(visitor);
                }
            }
            Self::DateArithmetic(function) => {
                for child in function.children.iter_mut().flatten() {
                    child.visit_if(visitor);
                }
            }
            Self::DateDiff(function) => {
                for child in function.children.iter_mut().flatten() {
                    child.visit_if(visitor);
                }
            }
            Self::DateTrunc(function) => {
                for child in function.children.iter_mut().flatten() {
                    child.visit_if(visitor);
                }
            }
            Self::DateParts(function) => {
                function.input.visit_if(visitor);
                for child in [&mut function.timezone, &mut function.iso8601]
                    .into_iter()
                    .flatten()
                {
                    child.visit_if(visitor);
                }
            }
            Self::Cast(function) => {
                function.input.visit_if(visitor);
                function.target.visit_if(visitor);
                for child in [
                    &mut function.format,
                    &mut function.on_error,
                    &mut function.on_null,
                ]
                .into_iter()
                .flatten()
                {
                    child.visit_if(visitor);
                }
            }
            Self::Replace(function) => {
                for operand in &mut function.operands {
                    operand.visit_if(visitor);
                }
            }
            Self::Regex(function) => {
                function.input.visit_if(visitor);
                function.pattern.visit_if(visitor);
                if let Some(options) = &mut function.options {
                    options.visit_if(visitor);
                }
            }
            Self::SortArray(function) => function.input.visit_if(visitor),
            Self::Javascript(function) => function.args.visit_if(visitor),
            Self::Trim(function) => {
                function.input.visit_if(visitor);
                if let Some(chars) = &mut function.chars {
                    chars.visit_if(visitor);
                }
            }
            Self::Conversion(function) => function.operand.visit_if(visitor),
            Self::FieldFunction(function) => {
                function.field.visit_if(visitor);
                function.input.visit_if(visitor);
                if let Some(value) = &mut function.value {
                    value.visit_if(visitor);
                }
            }
            Self::Measure(function) => function.operand.visit_if(visitor),
            Self::Sequence(function) => {
                for operand in &mut function.operands {
                    operand.visit_if(visitor);
                }
            }
            Self::Strings(function) => {
                for operand in &mut function.operands {
                    operand.visit_if(visitor);
                }
            }
            Self::StringPositions(function) => {
                for operand in &mut function.operands {
                    operand.visit_if(visitor);
                }
            }
            Self::Lookup(function) => {
                for operand in &mut function.operands {
                    operand.visit_if(visitor);
                }
            }
            Self::Set(function) => {
                for operand in &mut function.operands {
                    operand.visit_if(visitor);
                }
            }
            Self::Rounding(function) => {
                for operand in &mut function.operands {
                    operand.visit_if(visitor);
                }
            }
            Self::BinaryMath(function) => {
                for operand in function.operands.iter_mut() {
                    operand.visit_if(visitor);
                }
            }
            Self::Bounded(function) => {
                function
                    .dependency_n
                    .as_mut()
                    .unwrap_or(&mut function.n)
                    .visit_if(visitor);
                function
                    .dependency_input
                    .as_mut()
                    .unwrap_or(&mut function.input)
                    .visit_if(visitor);
            }
            Self::Quantile(quantile) => quantile
                .dependency_input
                .as_mut()
                .unwrap_or(&mut quantile.input)
                .visit_if(visitor),
            Self::ArrayFunction(function) => match function {
                Function::At(parts) | Function::In(parts) => {
                    for part in parts.iter_mut() {
                        part.visit_if(visitor);
                    }
                }
                Function::First(part) | Function::Last(part) | Function::Size(part) => {
                    part.visit_if(visitor)
                }
            },
            Self::Control(control) => match control {
                Control::Boolean { operands, .. } | Control::IfNull(operands) => {
                    for operand in operands {
                        operand.visit_if(visitor);
                    }
                }
                Control::Not(operand) => operand.visit_if(visitor),
                Control::Cond(parts) => {
                    for part in parts.iter_mut() {
                        part.visit_if(visitor);
                    }
                }
                Control::Switch {
                    branches, default, ..
                } => {
                    for (case, then) in branches {
                        case.visit_if(visitor);
                        then.visit_if(visitor);
                    }
                    if let Some(default) = default {
                        default.visit_if(visitor);
                    }
                }
            },
        }
    }
}
