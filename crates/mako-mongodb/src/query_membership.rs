//! Canonical OR-to-membership rewrites used before access-plan enumeration.
use super::{Comparison, Condition, Expression};
use crate::error::Result;
use std::collections::BTreeMap;
use std::sync::Arc;

impl Expression {
    pub(super) fn normalize_membership(self) -> Result<Self> {
        Ok(match self {
            Self::And(children) => {
                let mut children = normalize_children(children, false)?;
                if children.len() == 1 {
                    children.pop().unwrap()
                } else {
                    Self::And(children)
                }
            }
            Self::Or(children) => {
                let children = normalize_children(children, true)?;
                let mut groups: BTreeMap<Arc<[bson::FieldName]>, Vec<Condition>> = BTreeMap::new();
                let mut remaining = Vec::new();
                for child in children {
                    match child {
                        Self::Field(path, condition) if condition.can_join_membership() => {
                            groups.entry(path).or_default().push(condition);
                        }
                        child => remaining.push(child),
                    }
                }
                let mut output = Vec::new();
                for (path, mut conditions) in groups {
                    if conditions.len() > 1 {
                        output.push(normalize_in(path, conditions)?);
                    } else {
                        remaining.push(Self::Field(path, conditions.pop().unwrap()));
                    }
                }
                output.extend(remaining);
                if output.len() == 1 {
                    output.pop().unwrap()
                } else {
                    Self::Or(output)
                }
            }
            Self::Nor(children) => Self::Nor(
                children
                    .into_iter()
                    .map(Self::normalize_membership)
                    .collect::<Result<Vec<_>>>()?,
            ),
            Self::Field(path, Condition::And(mut conditions)) if conditions.len() == 1 => {
                Self::Field(path, conditions.pop().unwrap()).normalize_membership()?
            }
            Self::Field(path, Condition::In(conditions)) => normalize_in(path, conditions)?,
            other => other,
        })
    }
}

fn normalize_children(children: Vec<Expression>, disjunction: bool) -> Result<Vec<Expression>> {
    let mut direct = Vec::new();
    let mut absorbed = Vec::new();
    for child in children {
        match child.normalize_membership()? {
            Expression::Or(children) if disjunction => absorbed.extend(children),
            Expression::And(children) if !disjunction => absorbed.extend(children),
            child => direct.push(child),
        }
    }
    direct.extend(absorbed);
    Ok(direct)
}

pub(super) fn normalize_in(
    path: Arc<[bson::FieldName]>,
    conditions: Vec<Condition>,
) -> Result<Expression> {
    let mut equalities = BTreeMap::new();
    let mut regexes = Vec::new();
    for condition in conditions {
        match &condition {
            Condition::Compare(Comparison::Eq, value) => {
                // Index ordering uses the same binary-collation equality as
                // membership: numeric widths and string/symbol aliases share
                // a key. Keep the first value when equal operands coalesce.
                equalities
                    .entry(crate::ordered_key::encode(value)?)
                    .or_insert(condition);
            }
            _ => regexes.push(condition),
        }
    }
    let mut conditions: Vec<_> = equalities.into_values().collect();
    // The reference keeps regex children distinct, including repeated regexes.
    conditions.extend(regexes);
    Ok(match conditions.len() {
        0 => Expression::Always(false),
        1 => Expression::Field(path, conditions.pop().unwrap()),
        _ => Expression::Field(path, Condition::In(conditions)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::Query;
    use bson::{doc, Bson, Regex};

    #[test]
    fn membership_normalization_preserves_predicates_and_enables_common_point_plans() {
        let regex = Bson::RegularExpression(Regex {
            pattern: "^x".into(),
            options: "i".into(),
        });
        let queries = [
            doc! {"$or": [{"a": 1}, {"a": 2}, {"b": "x"}, {"b": "y"}, {"a": {"$gt": 3}}]},
            doc! {"$or": [{"a": regex.clone()}, {"a": "x"}, {"a": {"$eq": regex.clone()}}]},
            doc! {"$or": [{"a": null}, {"a": []}, {"a": {"b": 1}}, {"a": [1, 2]}]},
            doc! {"$or": [{"a.b": 1}, {"a.b": 2}, {"a": {"$elemMatch": {"b": 3}}}]},
        ];
        let values = [
            Bson::Null,
            Bson::Undefined,
            Bson::Int32(1),
            Bson::Int64(2),
            Bson::Double(1.0),
            Bson::Int32(4),
            Bson::String("Xylophone".into()),
            Bson::String("x".into()),
            Bson::String("y".into()),
            regex.clone(),
            Bson::Document(doc! {"b": 1}),
            Bson::Array(vec![]),
            Bson::Array(vec![1.into(), 2.into()]),
            Bson::Array(vec![Bson::Document(doc! {"b": 2})]),
        ];
        for filter in &queries {
            let original = Query::parse(filter).unwrap();
            let normalized = Query {
                root: original.root.clone().normalize_membership().unwrap(),
                literal_id: false,
                classic_group: original.classic_group,
            };
            let mut rows = vec![doc! {}];
            for value in &values {
                rows.push(doc! {"a": value.clone(), "b": value.clone()});
            }
            for row in rows {
                assert_eq!(
                    original.matches(&row).unwrap(),
                    normalized.matches(&row).unwrap(),
                    "{filter:?}: {row:?}"
                );
            }
        }
        let query = Query::parse(&queries[1]).unwrap();
        let Expression::Or(children) = query.root.normalize_membership().unwrap() else {
            panic!("literal regex must remain outside membership")
        };
        assert!(
            matches!(&children[0], Expression::Field(_, Condition::In(values)) if values.len() == 2)
        );
        assert!(matches!(
            &children[1],
            Expression::Field(
                _,
                Condition::Compare(Comparison::Eq, Bson::RegularExpression(_))
            )
        ));
        let query = Query::parse(&doc! {"$and": [
            {"$or": [{"_id": {"$gte": 1, "$lt": 2}}, {"_id": {"$gt": 2, "$lte": 3}}]},
            {"$or": [{"_id": 1}, {"_id": 3}]}
        ]})
        .unwrap();
        assert!(query.identifier_trials().unwrap().is_some());
    }
}
