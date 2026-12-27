//! BSON predicates for explain, derived from the optimized matcher.
use super::*;
use bson::{doc, FieldPath};

impl Query {
    /// Profiler settings expose the parsed match expression. Explicit logical
    /// operators, singleton memberships and expression order are observable.
    pub fn serialize_matcher(&self) -> Result<Document> {
        serialize_matcher(&self.root)
    }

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

    /// Residual pipeline stages keep the input order of comparisons.
    /// A comparison derived from $expr is shown before that expression.
    pub(crate) fn explain_pipeline_match(&self) -> Result<Document> {
        let mut doc = expression(&self.root)?;
        if matches!(self.root, Expression::Computed(_)) {
            if let Ok(terms) = doc.get_array_mut("$and") {
                terms.reverse();
            }
        }
        Ok(doc)
    }

    pub fn explain_secondary_parsed(&self) -> Result<Document> {
        let mut root = self.root.clone().normalize();
        order_secondary_explain(&mut root, None);
        expression(&root)
    }

    pub fn order_secondary_explain_filter(&mut self, indexed: Option<&[bson::FieldName]>) {
        order_secondary_explain(&mut self.root, indexed);
    }

    pub(crate) fn explain_index_filter(
        &self,
        plan: &crate::secondary_bounds::Plan,
        counting: bool,
    ) -> Result<Document> {
        let mut filter = self.explain_ordered_filter()?;
        if let Expression::Computed(expr) = &self.root {
            if let Some((path, op, value)) = expr.index_comparison() {
                // Removing a tight internal comparison during planning
                // simplifies its parent. Inexact null bounds keep the
                // conjunction until the final internal filter is removed.
                let tight =
                    !matches!(value, Bson::Null) || matches!(op, -1 | 2) || (op == 0 && counting);
                let key = path.join_names(".");
                if tight
                    && plan
                        .components
                        .iter()
                        .any(|c| c.name == key && c.logical != crate::index_bounds::Bounds::all())
                {
                    if let Ok(terms) = filter.get_array_mut("$and") {
                        if let [Bson::Document(only)] = terms.as_mut_slice() {
                            return Ok(std::mem::take(only));
                        }
                    }
                }
            }
        }
        Ok(filter)
    }

    pub fn explain_ordered_filter(&self) -> Result<Document> {
        let mut document = expression(&self.root)?;
        remove_rewrites(&mut document);
        Ok(document)
    }

    pub fn explain_filter(&self) -> Result<Document> {
        // Internal expression comparisons help index planning. A collection
        // scan evaluates the expression itself and drops those redundant terms.
        let mut document = self.explain_document()?;
        remove_rewrites(&mut document);
        Ok(document)
    }
}

fn serialize_matcher(value: &Expression) -> Result<Document> {
    fn predicate(value: &Condition) -> Result<Document> {
        match value {
            Condition::Not(child) => Ok(doc! {"$not":predicate(child)?}),
            Condition::In(values) if values.is_empty() => Ok(doc! {"$in":[]}),
            Condition::In(_) => {
                let mut value = condition(value)?;
                if let Some(one) = value.remove("$eq") {
                    return Ok(doc! {"$in":[one]});
                }
                if let Ok(regex) = value.get_str("$regex") {
                    return Ok(
                        doc! {"$in":[bson::Regex{pattern:regex.into(),options:value.get_str("$options").unwrap_or("").into()}]},
                    );
                }
                Ok(value)
            }
            Condition::ElemObject(child) => Ok(doc! {"$elemMatch":serialize_matcher(child)?}),
            _ => condition(value),
        }
    }
    Ok(match value {
        Expression::And(children) if children.is_empty() => Document::new(),
        Expression::And(children) | Expression::Or(children) | Expression::Nor(children) => {
            let name = match value {
                Expression::And(_) => "$and",
                Expression::Or(_) => "$or",
                _ => "$nor",
            };
            let mut parts = Vec::new();
            for child in children {
                // A field's operator list contributes predicates to the
                // surrounding conjunction. Explicit nested logical nodes stay.
                if let ("$and", Expression::Field(path, Condition::And(terms))) = (name, child) {
                    for term in terms {
                        parts.push(doc! {path.join_names("."):predicate(term)?});
                    }
                } else {
                    parts.push(serialize_matcher(child)?);
                }
            }
            doc! {name:parts}
        }
        Expression::Field(path, Condition::And(conditions)) => {
            let name = path.join_names(".");
            let fields = conditions
                .iter()
                .map(|c| Ok(doc! {name.clone():predicate(c)?}))
                .collect::<Result<Vec<_>>>()?;
            logical("$and", fields)
        }
        Expression::Field(_, Condition::Geo(p)) if p.bucket => p.source.clone(),
        Expression::Field(path, c) => doc! {path.join_names("."):predicate(c)?},
        Expression::Computed(expr) => {
            doc! {"$expr":expr.serialize_for_plan()?.materialize(crate::MAX_BSON_BYTES)?}
        }
        _ => expression(value)?,
    })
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
        Expression::Field(_, Condition::Geo(p)) if p.bucket => Ok(p.source.clone()),
        Expression::Field(path, value) => Ok(doc! {path.join_names("."):condition(value)?}),
        Expression::Schema(schema) => Ok(doc! {"$jsonSchema":schema.source()}),
        Expression::Text(request) => Ok(doc! {"$text":request.serialized()}),
        Expression::Where(body) => Ok(doc! {"$where":Bson::JavaScriptCode(body.to_string())}),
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
        Condition::Internal(operator, value) => doc! {operator.internal_name():value.clone()},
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
        Condition::Geo(predicate) => predicate.source.clone(),
        Condition::Near(near) => near.source.clone(),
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

fn remove_rewrites(document: &mut Document) {
    for (_, value) in document.iter_mut() {
        if let Bson::Array(children) = value {
            // Only the extra bound paired with an $expr is redundant.
            // Bucket min/max comparisons are themselves the fetch filter.
            if children
                .iter()
                .any(|v| v.as_document().is_some_and(|d| d.contains_key("$expr")))
            {
                children.retain(|child| {
                    !child.as_document().is_some_and(|child| {
                        child.values().any(|value| {
                            value.as_document().is_some_and(|value| {
                                value.keys().any(|name| name.starts_with("$_internalExpr"))
                            })
                        })
                    })
                });
            }
            for child in children {
                if let Bson::Document(child) = child {
                    remove_rewrites(child);
                }
            }
        }
    }
}

// Parsed queries retain matcher order. A bounded access plan places its
// indexed predicates first and orders the remaining filters by field.
fn order_secondary_explain(root: &mut Expression, indexed: Option<&[bson::FieldName]>) {
    fn kind(value: &Expression) -> u8 {
        match value {
            Expression::And(_) => 0,
            Expression::Or(_) => 1,
            Expression::Nor(_) => 19,
            Expression::Field(_, Condition::Not(_)) => 18,
            Expression::Field(_, Condition::Never) | Expression::Always(false) => 24,
            Expression::Field(_, condition) => condition.position_order(),
            Expression::Computed(_) => 23,
            Expression::Always(true) => 25,
            Expression::Schema(_) => 26,
            Expression::Text(_) => 22,
            Expression::Where(_) => 21,
        }
    }
    fn path(value: &Expression) -> Vec<u8> {
        match value {
            Expression::Field(_, Condition::Not(_) | Condition::Never) => Vec::new(),
            Expression::Field(path, _) => path.join_names(".").as_bytes().to_vec(),
            _ => Vec::new(),
        }
    }
    fn index(value: &Expression, indexed: &[bson::FieldName]) -> usize {
        match value {
            Expression::Field(path, _) => indexed
                .iter()
                .position(|name| *name == path.join_names("."))
                .unwrap_or(usize::MAX),
            Expression::And(children) | Expression::Or(children) | Expression::Nor(children) => {
                children
                    .iter()
                    .map(|child| index(child, indexed))
                    .min()
                    .unwrap_or(usize::MAX)
            }
            _ => usize::MAX,
        }
    }
    fn compare(
        left: &Expression,
        right: &Expression,
        indexed: Option<&[bson::FieldName]>,
    ) -> Ordering {
        let order = if let Some(indexed) = indexed {
            index(left, indexed)
                .cmp(&index(right, indexed))
                .then_with(|| path(left).cmp(&path(right)))
                .then_with(|| kind(left).cmp(&kind(right)))
        } else {
            kind(left)
                .cmp(&kind(right))
                .then_with(|| path(left).cmp(&path(right)))
        };
        if order != Ordering::Equal {
            return order;
        }
        match (left, right) {
            (Expression::And(left), Expression::And(right))
            | (Expression::Or(left), Expression::Or(right))
            | (Expression::Nor(left), Expression::Nor(right)) => {
                for (left, right) in left.iter().zip(right) {
                    let order = compare(left, right, indexed);
                    if order != Ordering::Equal {
                        return order;
                    }
                }
                left.len().cmp(&right.len())
            }
            (
                Expression::Field(left_path, Condition::Not(left)),
                Expression::Field(right_path, Condition::Not(right)),
            ) => compare(
                &Expression::Field(left_path.clone(), *left.clone()),
                &Expression::Field(right_path.clone(), *right.clone()),
                indexed,
            ),
            _ => Ordering::Equal,
        }
    }
    if let Expression::Field(_, Condition::ElemValue(child)) = root {
        if let Condition::And(terms) = child.as_mut() {
            terms.sort_by_key(Condition::position_order);
        }
    }
    if let Expression::And(children) | Expression::Or(children) | Expression::Nor(children) = root {
        for child in &mut *children {
            order_secondary_explain(child, indexed);
        }
        children.sort_by(|left, right| compare(left, right, indexed));
    }
}
