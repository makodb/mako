//! Parameterized classic query shapes, separate from matcher execution order.
use super::*;
use bson::FieldPath;

#[derive(Eq, Ord, PartialEq, PartialOrd)]
struct Shape {
    kind: u8,
    path: bson::FieldName,
    extra: Vec<u8>,
    children: Vec<Self>,
}

impl Shape {
    fn leaf(kind: u8, path: &[bson::FieldName]) -> Self {
        Self {
            kind,
            path: path.join_names("."),
            extra: Vec::new(),
            children: Vec::new(),
        }
    }

    fn group(kind: u8, children: Vec<Self>) -> Self {
        let mut flat = Vec::new();
        for child in children {
            if child.kind == 101 || child.kind == 102 {
                let value = child.kind == 102;
                if (kind == 0 && !value) || (kind != 0 && value) {
                    return Self::leaf(101 + u8::from(kind == 1), &[]);
                }
                continue;
            }
            if kind < 2 && child.kind == kind {
                flat.extend(child.children);
            } else {
                flat.push(child);
            }
        }
        if flat.is_empty() {
            return Self::leaf(101 + u8::from(kind != 1), &[]);
        }
        if kind < 2 && flat.len() == 1 {
            return flat.pop().unwrap();
        }
        flat.sort();
        Self {
            children: flat,
            ..Self::leaf(kind, &[])
        }
    }

    fn negated(self, null_comparison: bool) -> Self {
        if self.kind == 101 || self.kind == 102 {
            return Self::leaf(203 - self.kind, &[]);
        }
        Self {
            extra: vec![u8::from(null_comparison)],
            children: vec![self],
            ..Self::leaf(3, &[])
        }
    }

    fn encode(&self, bytes: &mut Vec<u8>) {
        bytes.push(self.kind);
        for part in [self.path.as_bytes(), self.extra.as_slice()] {
            bytes.extend_from_slice(&(part.len() as u64).to_le_bytes());
            bytes.extend_from_slice(part);
        }
        bytes.extend_from_slice(&(self.children.len() as u64).to_le_bytes());
        for child in &self.children {
            child.encode(bytes);
        }
    }
}

impl Query {
    pub fn cache_shape(&self) -> Result<Vec<u8>> {
        let root = self.root.clone().normalize_cache()?;
        let mut bytes = Vec::new();
        root.cache_shape().encode(&mut bytes);
        Ok(bytes)
    }
}

impl Expression {
    fn normalize_cache(self) -> Result<Self> {
        let normalize = |children: Vec<Self>| {
            children
                .into_iter()
                .map(Self::normalize_cache)
                .collect::<Result<Vec<_>>>()
        };
        match self {
            Self::And(children) => Self::And(normalize(children)?),
            Self::Or(children) => Self::Or(normalize(children)?),
            Self::Nor(children) => Self::Nor(normalize(children)?),
            Self::Field(path, condition) => Self::Field(path, condition.normalize_cache()?),
            other => other,
        }
        .normalize()
        .normalize_membership()
    }

    fn cache_null_comparison(&self) -> bool {
        match self {
            Self::Field(_, condition) => condition.cache_null_comparison(),
            Self::And(children) if children.len() == 1 => children[0].cache_null_comparison(),
            _ => false,
        }
    }

    fn cache_shape(&self) -> Shape {
        match self {
            Self::Nor(children) if children.len() == 1 => children[0]
                .cache_shape()
                .negated(children[0].cache_null_comparison()),
            Self::And(children) | Self::Or(children) | Self::Nor(children) => Shape::group(
                match self {
                    Self::And(_) => 0,
                    Self::Or(_) => 1,
                    _ => 2,
                },
                children.iter().map(Self::cache_shape).collect(),
            ),
            Self::Field(path, condition) => condition.cache_shape(path),
            Self::Computed(_) => Shape::leaf(100, &[]),
            Self::Text(_) => Shape::leaf(105, &[]),
            Self::Where(_) => Shape::leaf(106, &[]),
            Self::Schema(schema) => {
                let mut shape = Shape::leaf(104, &[]);
                shape.extra = bson::to_vec(schema.source()).expect("validated schema BSON");
                shape
            }
            Self::Always(value) => Shape::leaf(101 + u8::from(*value), &[]),
        }
    }
}

impl Condition {
    fn normalize_cache(self) -> Result<Self> {
        Ok(match self {
            Self::And(children) => {
                let mut normalized = children
                    .into_iter()
                    .map(Self::normalize_cache)
                    .collect::<Result<Vec<_>>>()?;
                if normalized.len() == 1 {
                    normalized.pop().unwrap()
                } else {
                    Self::And(normalized)
                }
            }
            Self::Not(child) => Self::Not(Box::new(child.normalize_cache()?)),
            Self::ElemObject(child) => Self::ElemObject(Box::new(child.normalize_cache()?)),
            Self::ElemValue(child) => Self::ElemValue(Box::new(child.normalize_cache()?)),
            Self::In(values) => match membership::normalize_in(Arc::from([]), values)? {
                Expression::Field(_, condition) => condition,
                Expression::Always(false) => Self::Never,
                _ => unreachable!("membership normalization produces a predicate or false"),
            },
            other => other,
        })
    }

    fn cache_null_comparison(&self) -> bool {
        matches!(
            self,
            Self::Compare(
                Comparison::Eq | Comparison::Lte | Comparison::Gte,
                Bson::Null
            )
        )
    }

    fn cache_shape(&self, path: &[bson::FieldName]) -> Shape {
        let mut shape = Shape::leaf(10 + self.position_order(), path);
        match self {
            Self::And(children) => {
                return Shape::group(
                    0,
                    children
                        .iter()
                        .map(|child| child.cache_shape(path))
                        .collect(),
                )
            }
            Self::Not(child) => {
                return child
                    .cache_shape(path)
                    .negated(child.cache_null_comparison());
            }
            Self::Compare(operator, value) => match (operator, value) {
                (Comparison::Gt, Bson::MinKey) => shape.extra.push(1),
                (Comparison::Lt, Bson::MaxKey) => shape.extra.push(2),
                _ => (),
            },
            Self::Regex(regex) => shape.extra = regex.cache_flags(),
            Self::In(values) => {
                let mut flags = std::collections::BTreeSet::new();
                let mut regex = false;
                for value in values {
                    if let Self::Regex(value) = value {
                        regex = true;
                        flags.extend(value.cache_flags());
                    }
                }
                shape.extra.push(u8::from(regex));
                shape.extra.extend(flags);
            }
            Self::ElemObject(value) => shape.children.push(value.cache_shape()),
            Self::ElemValue(value) => shape.children.push(value.cache_shape(&[])),
            Self::Never => shape = Shape::leaf(101, &[]),
            _ => (),
        }
        shape
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::doc;

    #[test]
    fn nested_membership_and_negation_match_reference_groups() {
        let leaves = [
            doc! {},
            doc! {"$nor":[{"value":{"$gte":1,"$lte":2}}]},
            doc! {"value":{"$ne":1}},
            doc! {"value":{"$not":{"$eq":2}}},
            doc! {"value":{"$nin":[1]}},
            doc! {"value":{"$not":{"$in":[2]}}},
            doc! {"value":{"$nin":[1,1.0]}},
            doc! {"value":{"$ne":null}},
            doc! {"value":{"$nin":[null]}},
            doc! {"value":{"$nin":[null,1]}},
            doc! {"value":{"$nin":[2,3]}},
            doc! {"value":{"$not":{"$in":[]}}},
            doc! {"value":{"$exists":false}},
            doc! {"value":{"$not":{"$exists":true}}},
            doc! {"$nor":[{"value":1}]},
            doc! {"value":{"$not":{"$gte":1,"$lte":2}}},
            doc! {"$or":[{"value":{"$not":{"$gte":3}}},{"value":{"$not":{"$lte":4}}}]},
            doc! {"value":{"$elemMatch":{"$eq":1}}},
            doc! {"value":{"$elemMatch":{"$in":[2]}}},
            doc! {"value":{"$elemMatch":{"$in":[3,3.0]}}},
            doc! {"value":{"$elemMatch":{"a":1}}},
            doc! {"value":{"$elemMatch":{"a":{"$in":[2]}}}},
            doc! {"value":{"$elemMatch":{"a":{"$in":[3,3.0]}}}},
            doc! {"value":{"$elemMatch":{"$or":[{"a":1},{"a":2}]}}},
            doc! {"value":{"$elemMatch":{"a":{"$in":[3,4]}}}},
        ];
        let groups = [
            0, 1, 2, 2, 2, 2, 2, 3, 3, 4, 4, 0, 5, 5, 2, 1, 6, 7, 7, 7, 8, 8, 8, 9, 9,
        ];
        assert_reference_groups(&leaves, &groups);
    }

    #[test]
    fn special_comparison_and_regex_shapes_match_reference_groups() {
        // Independent 8.0.38 explain results, with the same identifier OR and
        // common bounds in every query. Compare equivalence, not hash bytes.
        let mut leaves = Vec::new();
        for operator in ["$gt", "$gte", "$lt", "$lte"] {
            for value in [Bson::Int32(1), Bson::MinKey, Bson::MaxKey] {
                leaves.push(doc! {"value": {operator: value}});
            }
        }
        for operator in ["$eq", "$lte", "$gte"] {
            for value in [Bson::Int32(1), Bson::Null] {
                leaves.push(doc! {"value": {"$not": {operator: value}}});
            }
        }
        for flags in ["", "u", "i", "iu", "mi", "im", "s", "x"] {
            leaves.push(doc! {"value": {"$regex": "a", "$options": flags}});
        }
        let regex = |pattern: &str, options: &str| {
            Bson::RegularExpression(bson::Regex {
                pattern: pattern.into(),
                options: options.into(),
            })
        };
        for values in [
            vec![Bson::Int32(1), Bson::Int32(2)],
            vec![Bson::Int32(3), Bson::Int32(4), Bson::Int32(5)],
            vec![regex("a", "")],
            vec![regex("a", "i")],
            vec![regex("a", "i"), regex("b", "m")],
            vec![regex("a", "im")],
            vec![Bson::Int32(1), regex("a", "im")],
        ] {
            leaves.push(doc! {"value": {"$in": values}});
        }
        let groups = [
            0, 1, 0, 2, 2, 2, 3, 3, 4, 5, 5, 5, 6, 7, 8, 9, 10, 11, 12, 12, 13, 13, 14, 14, 15, 16,
            17, 17, 12, 13, 18, 14, 18,
        ];
        assert_reference_groups(&leaves, &groups);
    }

    fn assert_reference_groups(leaves: &[Document], groups: &[usize]) {
        let base = doc! {"$and":[
            {"$or":[{"_id":{"$gte":1,"$lt":151}},{"_id":{"$gte":152,"$lt":301}}]},
            {"_id":{"$lte":300}}
        ]};
        let shapes: Vec<_> = leaves
            .iter()
            .map(|leaf| {
                Query::parse(&doc! {"$and": [base.clone(), leaf.clone()]})
                    .unwrap()
                    .cache_shape()
                    .unwrap()
            })
            .collect();
        assert_eq!(shapes.len(), groups.len());
        for (left, shape) in shapes.iter().enumerate() {
            for (right, other) in shapes.iter().enumerate() {
                assert_eq!(
                    shape == other,
                    groups[left] == groups[right],
                    "shape {left} vs {right}: {:?} / {:?}",
                    leaves[left],
                    leaves[right],
                );
            }
        }
    }

    #[test]
    fn classic_shapes_share_parameters_and_commutative_order() {
        let queries = [
            doc! {"$and":[{"$or":[{"_id":{"$gte":1,"$lt":151}},{"_id":{"$gte":152,"$lt":301}}]},{"_id":{"$lte":300}}]},
            doc! {"$and":[{"_id":{"$lte":290}},{"$or":[{"_id":{"$lt":300,"$gte":250}},{"_id":{"$gte":200,"$lt":240}}]}]},
            doc! {"$and":[{"$and":[{"$or":[{"_id":{"$gte":1.0,"$lt":151.0}},{"_id":{"$gte":152.0,"$lt":301.0}}]},{"_id":{"$lte":300.0}}]}]},
        ];
        let expected = Query::parse(&queries[0]).unwrap().cache_shape().unwrap();
        for query in queries {
            assert_eq!(
                Query::parse(&query).unwrap().cache_shape().unwrap(),
                expected
            );
        }
        let equality = Query::parse(&doc! {"value":1})
            .unwrap()
            .cache_shape()
            .unwrap();
        assert_eq!(
            equality,
            Query::parse(&doc! {"value":{"$in":[2,2.0]}})
                .unwrap()
                .cache_shape()
                .unwrap()
        );
        assert_ne!(
            equality,
            Query::parse(&doc! {"value":{"$lt":1}})
                .unwrap()
                .cache_shape()
                .unwrap()
        );
    }
}
