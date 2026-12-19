//! Preserve each assignment's access-planning order when evaluating FETCH.
use super::{
    secondary_assignments::{condition_order, condition_shape, expression_order},
    Condition, Expression, Query,
};
use bson::FieldPath;
use std::collections::BTreeMap;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Shape(usize, bson::FieldName, u8, Vec<Shape>);

struct Context<'a> {
    selected: &'a BTreeMap<Vec<usize>, usize>,
    location: Vec<usize>,
}

pub(super) fn assigned(root: &Expression, selected: &BTreeMap<Vec<usize>, usize>) -> Query {
    Query {
        root: Context {
            selected,
            location: Vec::new(),
        }
        .expression(root)
        .0,
        literal_id: false,
        classic_group: false,
    }
}

fn group<T>(mut children: Vec<(T, Shape)>) -> (Vec<T>, usize, Vec<Shape>) {
    // Non-leaf tags inherit the first indexed child in canonical order. All
    // assignments here use one index; a later child's position is not a tie-break.
    let position = children
        .iter()
        .find(|(_, shape)| shape.0 != usize::MAX)
        .map_or(usize::MAX, |(_, shape)| shape.0);
    children.sort_by(|left, right| left.1.cmp(&right.1));
    let (values, shapes) = children.into_iter().unzip();
    (values, position, shapes)
}

impl Context<'_> {
    fn expression(&mut self, value: &Expression) -> (Expression, Shape) {
        if let Expression::Field(path, condition) = value {
            self.location.push(0);
            let (condition, shape) = self.condition(condition, path.join_names("."));
            self.location.pop();
            return (Expression::Field(path.clone(), condition), shape);
        }
        let operator = match value {
            Expression::And(_) => 0,
            Expression::Or(_) => 1,
            Expression::Nor(_) => 19,
            Expression::Computed(_) => 23,
            Expression::Schema(_) => 44,
            Expression::Text(_) => 25,
            Expression::Where(_) => 26,
            Expression::Always(false) => 24,
            Expression::Always(true) => 25,
            Expression::Field(_, _) => unreachable!(),
        };
        let source = match value {
            Expression::And(children) | Expression::Or(children) | Expression::Nor(children) => {
                children
            }
            _ => {
                return (
                    value.clone(),
                    Shape(usize::MAX, bson::FieldName::default(), operator, Vec::new()),
                )
            }
        };
        let mut ordered: Vec<_> = source.iter().enumerate().collect();
        ordered.sort_by_cached_key(|(_, child)| expression_order(child));
        let children = ordered
            .into_iter()
            .map(|(i, child)| {
                self.location.push(i);
                let result = self.expression(child);
                self.location.pop();
                result
            })
            .collect();
        let (children, position, shapes) = group(children);
        let root = match value {
            Expression::And(_) => Expression::And(children),
            Expression::Or(_) => Expression::Or(children),
            Expression::Nor(_) => Expression::Nor(children),
            _ => unreachable!(),
        };
        (
            root,
            Shape(position, bson::FieldName::default(), operator, shapes),
        )
    }

    fn condition(&mut self, value: &Condition, path: impl AsRef<[u8]>) -> (Condition, Shape) {
        let path = path.as_ref();
        let selected = self.selected.get(&self.location).copied();
        let mut position = selected.unwrap_or(usize::MAX);
        let mut shapes = Vec::new();
        let condition = match value {
            Condition::And(children) => {
                let mut ordered: Vec<_> = children.iter().enumerate().collect();
                ordered.sort_by_cached_key(|(_, child)| condition_shape(child, path));
                let children = ordered
                    .into_iter()
                    .map(|(i, child)| {
                        self.location.push(i);
                        let result = self.condition(child, path);
                        self.location.pop();
                        result
                    })
                    .collect();
                let (children, inherited, child_shapes) = group(children);
                position = inherited;
                shapes = child_shapes;
                Condition::And(children)
            }
            Condition::Not(child) => {
                self.location.push(0);
                let (child, mut shape) = self.condition(child, path);
                self.location.pop();
                // A negation's index tag belongs to its immediate predicate.
                if let Some(selected) = selected {
                    shape.0 = selected;
                }
                position = shape.0;
                shapes.push(shape);
                Condition::Not(Box::new(child))
            }
            Condition::ElemObject(child) => {
                self.location.push(0);
                let (child, shape) = self.expression(&child.clone().normalize());
                self.location.pop();
                position = shape.0;
                shapes.push(shape);
                Condition::ElemObject(Box::new(child))
            }
            Condition::ElemValue(child) => {
                self.location.push(0);
                let (child, shape) = self.condition(child, "");
                self.location.pop();
                shapes = if matches!(child, Condition::And(_)) {
                    shape.3
                } else {
                    vec![shape]
                };
                Condition::ElemValue(Box::new(child))
            }
            // Membership's operands are not match-expression child nodes.
            _ => value.clone(),
        };
        let name = if matches!(value, Condition::And(_) | Condition::Not(_)) {
            b"".as_slice()
        } else {
            path
        };
        (
            condition,
            Shape(position, name.into(), condition_order(value), shapes),
        )
    }
}
