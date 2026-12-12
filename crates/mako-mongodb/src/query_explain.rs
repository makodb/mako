//! BSON predicates for explain, derived from the optimized matcher.
use super::*;
use bson::{doc, FieldPath};

impl Query {
    /// Explain can select the direct lookup after reducing a single equality.
    /// Inspect the small tree first instead of cloning unrelated large queries.
    pub fn normalize_explain_point(&mut self) {
        fn equality(condition: &Condition) -> bool {
            match condition {
                Condition::And(children) | Condition::In(children) if children.len() == 1 => {
                    equality(&children[0])
                }
                Condition::Compare(Comparison::Eq, _) => true,
                _ => false,
            }
        }
        fn point(expression: &Expression) -> bool {
            match expression {
                Expression::And(children) | Expression::Or(children) if children.len() == 1 => {
                    point(&children[0])
                }
                Expression::Field(path, condition) if path.as_ref() == ["_id"] => {
                    equality(condition)
                }
                _ => false,
            }
        }
        if point(&self.root) {
            self.normalize();
        }
    }

    pub fn explain_document(&self) -> Result<Document> {
        expression(&self.root.clone().normalize())
    }

    pub fn explain_filter(&self) -> Result<Document> {
        // Internal expression comparisons help index planning. A collection
        // scan evaluates the expression itself and drops those redundant terms.
        fn remove_rewrites(document: &mut Document) {
            for (_, value) in document.iter_mut() {
                if let Bson::Array(children) = value {
                    children.retain(|child| {
                        !child.as_document().is_some_and(|child| {
                            child.values().any(|value| {
                                value.as_document().is_some_and(|value| {
                                    value.keys().any(|name| name.starts_with("$_internalExpr"))
                                })
                            })
                        })
                    });
                    for child in children {
                        if let Bson::Document(child) = child {
                            remove_rewrites(child);
                        }
                    }
                }
            }
        }
        let mut document = self.explain_document()?;
        remove_rewrites(&mut document);
        Ok(document)
    }
}

fn logical(operator: &str, children: Vec<Document>) -> Document {
    if operator == "$and" && children.is_empty() {
        return Document::new();
    }
    if matches!(operator, "$and" | "$or") && children.len() == 1 {
        return children.into_iter().next().unwrap();
    }
    doc! {operator: children}
}

fn expression(value: &Expression) -> Result<Document> {
    match value {
        Expression::Nor(children) if children.len() == 1 => match &children[0] {
            Expression::Field(path, value) => {
                Ok(doc! {path.join_names("."):{"$not":condition(value)?}})
            }
            _ => Ok(doc! {"$nor":[expression(&children[0])?]}),
        },
        Expression::And(children) | Expression::Or(children) | Expression::Nor(children) => {
            let operator = match value {
                Expression::And(_) => "$and",
                Expression::Or(_) => "$or",
                _ => "$nor",
            };
            let children = children
                .iter()
                .map(expression)
                .collect::<Result<Vec<_>>>()?;
            Ok(logical(operator, children))
        }
        Expression::Field(_, Condition::Never) => Ok(doc! {"$alwaysFalse":1}),
        Expression::Field(_, Condition::In(values)) if values.is_empty() => {
            Ok(doc! {"$alwaysFalse":1})
        }
        Expression::Field(path, Condition::And(children)) => Ok(logical(
            "$and",
            children
                .iter()
                .map(|value| expression(&Expression::Field(path.clone(), value.clone())))
                .collect::<Result<_>>()?,
        )),
        Expression::Field(path, value) => Ok(doc! {path.join_names("."):condition(value)?}),
        Expression::Schema(schema) => Ok(doc! {"$jsonSchema":schema.source()}),
        Expression::Computed(value) => {
            let value = value.serialize_for_plan()?;
            let expression = doc! {"$expr":value.materialize(crate::MAX_BSON_BYTES)?};
            Ok(match super::diagnostic::rewritten_bson(&value)? {
                Some(rewrite) => doc! {"$and":[expression,rewrite]},
                None => expression,
            })
        }
        Expression::Always(true) => Ok(Document::new()),
        Expression::Always(false) => Ok(doc! {"$alwaysFalse":1}),
    }
}

fn condition(value: &Condition) -> Result<Document> {
    Ok(match value {
        Condition::And(children) => {
            let mut result = Document::new();
            for child in children {
                for (name, value) in condition(child)? {
                    if result.contains_key(&name) {
                        return Err(Error::unsupported("explain serialization of repeated element-match operators is not implemented"));
                    }
                    result.insert(name, value);
                }
            }
            result
        }
        Condition::Not(child) => doc! {"$not":condition(child)?},
        Condition::Compare(operator, value) => {
            doc! {match operator { Comparison::Eq => "$eq", Comparison::Lt => "$lt", Comparison::Lte => "$lte", Comparison::Gt => "$gt", Comparison::Gte => "$gte" }:value.clone()}
        }
        Condition::In(children) => {
            if children.is_empty() {
                return Ok(doc! {"$alwaysFalse":1});
            }
            let mut values = Vec::new();
            for child in children {
                values.push(match child {
                    Condition::Compare(Comparison::Eq, value) => value.clone(),
                    Condition::Regex(regex) => Bson::RegularExpression(regex.bson()),
                    _ => {
                        return Err(Error::unsupported(
                            "explain serialization of this membership predicate is not implemented",
                        ))
                    }
                });
            }
            // Matcher membership already retains BSON identity; use its comparator
            // for canonical ordering without converting numbers through JSON.
            let values = sorted_members(values)?;
            let mut unique = Vec::new();
            for value in values {
                if unique
                    .last()
                    .map(|last| compare(last, &value))
                    .transpose()?
                    != Some(Ordering::Equal)
                {
                    unique.push(value);
                }
            }
            if unique.len() == 1 {
                match unique.pop().unwrap() {
                    Bson::RegularExpression(regex) => regex_document(regex),
                    value => doc! {"$eq":value},
                }
            } else {
                doc! {"$in":unique}
            }
        }
        Condition::Regex(regex) => regex_document(regex.bson()),
        Condition::Exists => doc! {"$exists":true},
        Condition::Types(types) => {
            doc! {"$type":types.diagnostic().into_iter().map(|(_, value)| value).collect::<Vec<_>>()}
        }
        Condition::Modulo(modulo) => modulo.explain_document(),
        Condition::Bits(bits) => bits.explain_document(),
        Condition::Size(size) => doc! {"$size":*size as i32},
        Condition::ElemObject(child) => doc! {"$elemMatch":expression(&child.clone().normalize())?},
        Condition::ElemValue(child) => doc! {"$elemMatch":condition(child)?},
        Condition::Never => doc! {"$alwaysFalse":1},
    })
}

fn regex_document(regex: bson::Regex) -> Document {
    let mut document = doc! {"$regex":regex.pattern};
    if !regex.options.is_empty() {
        document.insert("$options", regex.options);
    }
    document
}

fn sorted_members(mut values: Vec<Bson>) -> Result<Vec<Bson>> {
    if values.len() < 2 {
        return Ok(values);
    }
    let length = values.len();
    let right = values.split_off(length / 2);
    let mut left = sorted_members(values)?.into_iter().peekable();
    let mut right = sorted_members(right)?.into_iter().peekable();
    let mut result = Vec::with_capacity(length);
    while let (Some(l), Some(r)) = (left.peek(), right.peek()) {
        crate::session_cache::check_interrupt()?;
        result.push(if compare(l, r)? != Ordering::Greater {
            left.next().unwrap()
        } else {
            right.next().unwrap()
        });
    }
    result.extend(left);
    result.extend(right);
    Ok(result)
}
