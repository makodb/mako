//! Query-tree rules for the native text predicate.
use super::{Condition, Expression, Query};
use crate::{
    error::{Error, Result},
    text_search::Request,
};
use bson::{Bson, Document, FieldPath};
use std::sync::Arc;

pub(super) fn validate(root: &Expression) -> Result<()> {
    fn walk(expr: &Expression, nor: bool, count: &mut u32, forbidden: &mut bool, near: &mut bool) {
        match expr {
            Expression::Text(_) => {
                *count += 1;
                *forbidden |= nor;
            }
            Expression::Field(_, Condition::Near(_)) => *near = true,
            Expression::And(children) | Expression::Or(children) | Expression::Nor(children) => {
                for child in children {
                    walk(
                        child,
                        nor || matches!(expr, Expression::Nor(_)),
                        count,
                        forbidden,
                        near,
                    );
                }
            }
            _ => (),
        }
    }
    let (mut count, mut nor, mut near) = (0, false, false);
    walk(root, false, &mut count, &mut nor, &mut near);
    if count > 1 {
        return Err(Error::bad_value("Too many text expressions"));
    }
    if nor {
        return Err(Error::bad_value("text expression not allowed in nor"));
    }
    if count > 0 && near {
        return Err(Error::bad_value(
            "text and geoNear not allowed in same query",
        ));
    }
    Ok(())
}

fn request(expr: &Expression) -> Option<&Request> {
    match expr {
        Expression::Text(text) => Some(text),
        Expression::And(children) | Expression::Or(children) => children.iter().find_map(request),
        _ => None,
    }
}

impl Query {
    pub(crate) fn text(&self) -> Option<&Request> {
        request(&self.root)
    }

    /// Aggregation checks placement before optimizing away query branches.
    pub(crate) fn text_under_or(&self) -> bool {
        fn visit(expr: &Expression) -> bool {
            match expr {
                Expression::And(children) => children.iter().any(visit),
                Expression::Or(_) => request(expr).is_some(),
                _ => false,
            }
        }
        visit(&self.root)
    }

    pub(crate) fn text_root_or(&self) -> bool {
        let mut root = &self.root;
        while let Expression::And(children) = root {
            let [only] = children.as_slice() else {
                return false;
            };
            root = only;
        }
        matches!(root,Expression::Or(children) if children.iter().any(|term|matches!(term,Expression::Text(_))))
    }

    /// A scalar constraint above the OR can also narrow an ordinary
    /// branch using the same key. Retain the original filter above it.
    pub(crate) fn text_branch_bounds(self, outer: &Self, pattern: &Document) -> Self {
        if let Expression::Field(path, Condition::Compare(..)) = &outer.root {
            if pattern.contains_key(path.join_names(".")) {
                return self.and(outer.clone());
            }
        }
        self
    }

    pub(crate) fn bind_text(&mut self, spec: &Document) -> Result<()> {
        fn bind(expr: &mut Expression, spec: &Document) -> Result<()> {
            match expr {
                Expression::Text(request) => Arc::make_mut(request).bind(spec)?,
                Expression::And(children) | Expression::Or(children) => {
                    for child in children {
                        bind(child, spec)?;
                    }
                }
                _ => (),
            }
            Ok(())
        }
        bind(&mut self.root, spec)?;
        if !self.text_alternatives().is_empty() {
            self.root = self.root.clone().normalize_membership()?;
        }
        Ok(())
    }

    pub(crate) fn text_score(&self, doc: &Document) -> Result<Option<f64>> {
        // An alternate OR branch may have admitted the document without
        // satisfying the other predicates on the branch containing TEXT.
        fn score(e: &Expression, doc: &Document, inside_or: bool) -> Result<Option<f64>> {
            match e {
                Expression::Text(text) => text.score(doc),
                Expression::Or(children) | Expression::And(children) => {
                    let mut branch = None;
                    let or = matches!(e, Expression::Or(_));
                    for child in children {
                        if request(child).is_some() {
                            branch = Some(child);
                        } else if !or && inside_or && !child.matches(doc.into())? {
                            return Ok(None);
                        }
                    }
                    match branch {
                        Some(child) => score(child, doc, inside_or || or),
                        None => Ok(None),
                    }
                }
                _ => Ok(None),
            }
        }
        score(&self.root, doc, false)
    }

    // The prefix must be constrained within the same OR branch as TEXT.
    // The partial filter may also be implied by the surrounding conjunction.
    pub(crate) fn text_prefix(&self, spec: &Document) -> Result<Option<Vec<Bson>>> {
        fn branch(e: &Expression) -> Option<&Expression> {
            match e {
                Expression::Or(children) => {
                    let child = children.iter().find(|e| request(e).is_some())?;
                    branch(child).or(Some(child))
                }
                Expression::And(children) => children.iter().find_map(branch),
                _ => None,
            }
        }
        fn point(c: &Condition) -> Option<&Bson> {
            match c {
                Condition::Compare(super::Comparison::Eq, value) => Some(value),
                Condition::And(list) => list.iter().find_map(point),
                Condition::In(list) if list.len() == 1 => point(&list[0]),
                _ => None,
            }
        }
        fn equality<'a>(e: &'a Expression, name: &bson::FieldName) -> Option<&'a Bson> {
            match e {
                Expression::And(children) => children.iter().find_map(|e| equality(e, name)),
                Expression::Field(path, c) if path.join_names(".") == *name => point(c),
                _ => None,
            }
        }
        let local = branch(&self.root);
        if !self.permits_partial_index(spec)? {
            let Some(child) = local else { return Ok(None) };
            let restricted = Self {
                root: child.clone(),
                literal_id: false,
                classic_group: false,
            };
            if !restricted.permits_partial_index(spec)? {
                return Ok(None);
            }
        }
        let root = local.unwrap_or(&self.root);
        Ok(spec
            .get_document("key")
            .expect("text index")
            .keys()
            .take_while(|k| *k != "_fts")
            .map(|name| equality(root, name).cloned())
            .collect())
    }

    /// A text index has one scalar suffix per document. Filter those key
    /// components after deduplication, before reading the document. Missing
    /// and null share an encoding, so leave null semantics to FETCH.
    pub(crate) fn text_suffix(
        &self,
        index: &crate::secondary_scan::Index,
    ) -> Result<Option<(crate::secondary_bounds::Plan, Self)>> {
        use crate::index_bounds::Bounds;
        fn exact(condition: &Condition) -> bool {
            match condition {
                Condition::Compare(_, value) => !matches!(
                    value,
                    Bson::Null | Bson::MinKey | Bson::MaxKey | Bson::Array(_) | Bson::Undefined
                ),
                Condition::In(list) | Condition::And(list) => list.iter().all(exact),
                _ => false,
            }
        }
        fn collect(
            expr: &Expression,
            names: &[&bson::FieldName],
            bounds: &mut [Bounds],
            filters: &mut Vec<Expression>,
        ) -> Result<()> {
            match expr {
                Expression::And(children) => {
                    for child in children {
                        collect(child, names, bounds, filters)?;
                    }
                }
                Expression::Field(path, condition) if exact(condition) => {
                    let name = path.join_names(".");
                    if let Some(pos) = names.iter().position(|field| **field == name) {
                        if let Some(range) = super::bounds::secondary_condition(condition, false)? {
                            bounds[pos] = bounds[pos].intersect(&range);
                            filters.push(expr.clone());
                        }
                    }
                }
                _ => (),
            }
            Ok(())
        }
        let key = index.spec.get_document("key").expect("text index");
        let start = key.keys().position(|k| k == "_ftsx").expect("text score") + 1;
        if start == key.len() || self.trivially_false() {
            return Ok(None);
        }
        let names: Vec<_> = key.keys().skip(start).collect();
        let mut bounds = vec![Bounds::all(); key.len()];
        let mut filters = Vec::new();
        collect(&self.root, &names, &mut bounds[start..], &mut filters)?;
        if filters.is_empty() {
            return Ok(None);
        }
        let mut query = Self {
            root: Expression::And(filters),
            literal_id: false,
            classic_group: false,
        };
        query.normalize();
        query.order_secondary_explain_filter(Some(&names.into_iter().cloned().collect::<Vec<_>>()));
        Ok(Some((
            crate::secondary_bounds::Plan::from_logical(index, bounds)?,
            query,
        )))
    }

    /// Residual predicates for a single text branch. Prefix equality has
    /// already been applied by the term seeks.
    pub(crate) fn text_residual(&self, prefix: &Document) -> Self {
        fn keep(expr: &mut Expression, prefix: &mut Document) -> bool {
            match expr {
                Expression::Text(_) => false,
                Expression::And(list) => {
                    list.retain_mut(|child| keep(child, prefix));
                    !list.is_empty()
                }
                Expression::Field(path, Condition::Compare(super::Comparison::Eq, _)) => {
                    prefix.remove(path.join_names(".")).is_none()
                }
                _ => true,
            }
        }
        let mut result = self.clone();
        if !keep(&mut result.root, &mut prefix.clone()) {
            result.root = Expression::And(Vec::new());
        }
        result.normalize();
        result
    }

    /// Isolate the independently indexed branches and any predicate above
    /// their union. Normalize repeated equalities in just the non-text arm.
    pub(crate) fn split_text_or(&mut self) -> Result<(Self, Vec<Self>, Self)> {
        fn query(root: Expression) -> Query {
            Query {
                root,
                literal_id: false,
                classic_group: false,
            }
        }
        self.normalize();
        let mut outer = match &self.root {
            Expression::And(terms) => terms.clone(),
            root => vec![root.clone()],
        };
        let pos = outer
            .iter()
            .position(|expr| request(expr).is_some())
            .expect("resolved text query");
        let Expression::Or(mut children) = outer.remove(pos) else {
            return Err(Error::unsupported("nested text disjunction"));
        };
        let pos = children
            .iter()
            .position(|expr| request(expr).is_some())
            .unwrap();
        let text = query(children.remove(pos));
        if !text.text_alternatives().is_empty() {
            return Err(Error::unsupported("nested text disjunction"));
        }
        let alternatives = match Expression::Or(children).normalize() {
            Expression::Or(terms) => terms,
            term => vec![term],
        };
        let mut terms = alternatives.clone();
        terms.push(text.root.clone());
        let filter = query(Expression::And(outer.clone()).normalize());
        outer.push(Expression::Or(terms));
        self.root = Expression::And(outer).normalize();
        Ok((text, alternatives.into_iter().map(query).collect(), filter))
    }

    /// Every other disjunct at each OR containing $text needs its own
    /// access path. A separate cursor visits these after the term scans.
    pub(crate) fn text_alternatives(&self) -> Vec<Query> {
        fn walk(expr: &Expression, out: &mut Vec<Query>) {
            match expr {
                Expression::Or(children) if request(expr).is_some() => {
                    for child in children {
                        if request(child).is_some() {
                            walk(child, out);
                        } else {
                            out.push(Query {
                                root: child.clone(),
                                literal_id: false,
                                classic_group: false,
                            });
                        }
                    }
                }
                Expression::And(children) => children.iter().for_each(|e| walk(e, out)),
                _ => (),
            }
        }
        let mut result = Vec::new();
        walk(&self.root, &mut result);
        result
    }
}
