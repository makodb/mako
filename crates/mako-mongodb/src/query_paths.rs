//! Split movable match clauses and rewrite field aliases before evaluation.
use super::{Condition, Expression, Query};
use crate::expression::Dependencies;

impl Query {
    pub fn needs_lookup_reexecution(&mut self, names: &[bson::FieldName]) -> bool {
        let mut found = false;
        self.visit_computations(&mut |expression| {
            found |= expression.references_bound(names) || expression.uses_random();
        });
        found
    }

    pub fn dependencies(&mut self, dependencies: &mut Dependencies) {
        self.root.dependencies(dependencies);
    }

    pub(crate) fn any_of(queries: Vec<Self>) -> Self {
        Self {
            classic_group: queries.iter().any(|q| q.classic_group),
            literal_id: false,
            root: Expression::Or(queries.into_iter().map(|q| q.root).collect()),
        }
    }

    pub fn and(mut self, other: Self) -> Self {
        // Adjacent $match stages can repeat one comparison. Collapse
        // identical scalar predicates without comparing whole BSON objects
        // (where field order matters), or folding dynamic expressions.
        fn comparison(
            expr: &Expression,
        ) -> Option<(&[bson::FieldName], super::Comparison, &bson::Bson)> {
            let mut expr = expr;
            while let Expression::And(children) = expr {
                let [child] = children.as_slice() else {
                    return None;
                };
                expr = child;
            }
            let Expression::Field(path, condition) = expr else {
                return None;
            };
            let mut condition = condition;
            while let Condition::And(children) = condition {
                let [child] = children.as_slice() else {
                    return None;
                };
                condition = child;
            }
            let Condition::Compare(op, value) = condition else {
                return None;
            };
            (!matches!(value, bson::Bson::Document(_) | bson::Bson::Array(_)))
                .then_some((path, *op, value))
        }
        if let Some(right) = comparison(&other.root) {
            fn contains(
                expr: &Expression,
                right: (&[bson::FieldName], super::Comparison, &bson::Bson),
            ) -> bool {
                match expr {
                    Expression::And(children) => children.iter().any(|c| contains(c, right)),
                    _ => comparison(expr) == Some(right),
                }
            }
            if contains(&self.root, right) {
                return self;
            }
            // (text OR (A AND B)) AND A only needs B on the second
            // branch. If the whole branch is A the OR is always true.
            // Simplify before requiring an index for every alternative.
            if self.text().is_some() {
                fn keep(
                    expr: &mut Expression,
                    right: (&[bson::FieldName], super::Comparison, &bson::Bson),
                ) -> bool {
                    match expr {
                        Expression::And(list) => {
                            list.retain_mut(|e| keep(e, right));
                            !list.is_empty()
                        }
                        Expression::Or(list) => list.iter_mut().all(|e| keep(e, right)),
                        _ => comparison(expr) != Some(right),
                    }
                }
                if !keep(&mut self.root, right) {
                    return other;
                }
            }
        }
        self.combine_stages(other)
    }

    // A residual $match keeps repeated predicates in its stage description.
    pub(crate) fn combine_stages(self, other: Self) -> Self {
        let mut children = match self.root {
            Expression::And(children) => children,
            root => vec![root],
        };
        match other.root {
            Expression::And(next) => children.extend(next),
            next => children.push(next),
        }
        Self {
            root: Expression::And(children),
            literal_id: false,
            classic_group: self.classic_group || other.classic_group,
        }
    }

    pub fn match_all(&self) -> bool {
        matches!(&self.root, Expression::Always(true))
            || matches!(&self.root, Expression::And(children) if children.is_empty())
    }

    pub(crate) fn root_disjunction(&self) -> bool {
        matches!(self.root, Expression::Or(_))
    }

    pub fn descend_for_lookup(&self, output: &[bson::FieldName]) -> Option<Self> {
        let mut query = self.clone();
        if !query.root.descend_for_lookup(output) {
            return None;
        }
        query.literal_id = false;
        Some(query)
    }

    pub fn split_for_transform(
        self,
        translate: &impl Fn(&[bson::FieldName]) -> Option<Vec<bson::FieldName>>,
        renames: bool,
    ) -> (Option<Self>, Option<Self>) {
        let (before, after) = self.root.split(translate);
        let literal_id = self.literal_id && !(before.is_some() && (renames || after.is_some()));
        (
            before.map(|root| Self {
                root,
                literal_id,
                classic_group: self.classic_group,
            }),
            after.map(|root| Self {
                root,
                literal_id,
                classic_group: self.classic_group,
            }),
        )
    }
}

impl Expression {
    fn descend_for_lookup(&mut self, output: &[bson::FieldName]) -> bool {
        match self {
            Self::And(children) | Self::Or(children) | Self::Nor(children) => {
                !children.is_empty()
                    && children
                        .iter_mut()
                        .all(|child| child.descend_for_lookup(output))
            }
            Self::Field(path, condition)
                if path.len() > output.len()
                    && path.starts_with(output)
                    && condition.permits_lookup_descent() =>
            {
                // Unlike transform dependencies, descent retains numeric
                // suffixes: joined.a.0 becomes a.0 in the foreign query.
                *path = path[output.len()..].to_vec().into();
                true
            }
            _ => false,
        }
    }

    fn dependencies(&mut self, dependencies: &mut Dependencies) {
        match self {
            Self::And(children) | Self::Or(children) | Self::Nor(children) => {
                for child in children {
                    child.dependencies(dependencies);
                }
            }
            Self::Always(_) => (),
            Self::Computed(expression) => expression.dependencies(dependencies),
            Self::Schema(_) | Self::Text(_) | Self::Where(_) => dependencies.whole = true,
            Self::Field(path, _) => dependencies.insert(&path[..numeric_parent(path)]),
        }
    }

    fn split(
        mut self,
        translate: &impl Fn(&[bson::FieldName]) -> Option<Vec<bson::FieldName>>,
    ) -> (Option<Self>, Option<Self>) {
        if self.rewrite_paths(translate, false) {
            self.rewrite_paths(translate, true);
            return (Some(self), None);
        }
        match self {
            Self::And(children) => {
                let (mut before, mut after) = (Vec::new(), Vec::new());
                for child in children {
                    let (left, right) = child.split(translate);
                    before.extend(left);
                    after.extend(right);
                }
                (
                    (!before.is_empty()).then_some(Self::And(before)),
                    (!after.is_empty()).then_some(Self::And(after)),
                )
            }
            Self::Nor(children) => {
                let (mut before, mut after) = (Vec::new(), Vec::new());
                for mut child in children {
                    if child.rewrite_paths(translate, false) {
                        child.rewrite_paths(translate, true);
                        before.push(child);
                    } else {
                        after.push(child);
                    }
                }
                (
                    (!before.is_empty()).then_some(Self::Nor(before)),
                    (!after.is_empty()).then_some(Self::Nor(after)),
                )
            }
            other => (None, Some(other)),
        }
    }

    fn rewrite_paths(
        &mut self,
        translate: &impl Fn(&[bson::FieldName]) -> Option<Vec<bson::FieldName>>,
        apply: bool,
    ) -> bool {
        match self {
            Self::And(children) | Self::Or(children) | Self::Nor(children) => children
                .iter_mut()
                .all(|child| child.rewrite_paths(translate, apply)),
            Self::Always(value) => *value,
            Self::Schema(_) | Self::Text(_) | Self::Where(_) => false,
            Self::Computed(expression) => {
                // Random predicates retain their execution point, including
                // when a lookup cache contains the stages before this filter.
                !expression.uses_random() && expression.rewrite_fields(translate, apply)
            }
            Self::Field(path, _) => {
                // A canonical numeric component can select an array position.
                // Its dependency includes that entire parent, unlike an $expr
                // field path or a name with leading zeroes.
                let end = numeric_parent(path);
                let Some(mut replacement) = translate(&path[..end]) else {
                    return false;
                };
                if apply {
                    replacement.extend_from_slice(&path[end..]);
                    *path = replacement.into();
                }
                true
            }
        }
    }
}

impl Condition {
    fn permits_lookup_descent(&self) -> bool {
        match self {
            Self::And(children) | Self::In(children) => {
                children.iter().all(Self::permits_lookup_descent)
            }
            Self::Not(child) => child.permits_lookup_descent(),
            Self::ElemObject(_) | Self::ElemValue(_) => false,
            _ => true,
        }
    }
}

fn numeric_parent(path: &[bson::FieldName]) -> usize {
    path.iter()
        .enumerate()
        .skip(1)
        .find_map(|(index, part)| {
            (part == "0"
                || (!part.starts_with('0')
                    && !part.is_empty()
                    && part.bytes().all(|byte| byte.is_ascii_digit())))
            .then_some(index)
        })
        .unwrap_or(path.len())
}
