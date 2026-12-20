//! Canonical planner diagnostics are built only after plan selection fails.
//! Keep their normalization separate from the executable matcher and its caches.
use super::*;
use crate::bson_diagnostic as bson_text;
use crate::expression_value::Data;
use bson::FieldPath;
use std::collections::{BTreeMap, BTreeSet};
#[path = "query_partial.rs"]
mod partial;

const GEO: u8 = 22;
const NEAR: u8 = 24;

pub(crate) enum ProjectionSpec<'a> {
    Bson(&'a Document),
    Shared(&'a Value),
}

pub(crate) struct PlanContext<'a> {
    pub database: &'a str,
    pub collection: &'a str,
    pub query: &'a Query,
    pub batch_size: Option<usize>,
    pub limit: Option<u64>,
    pub skip: u64,
    pub sort: Option<&'a Document>,
    pub projection: Option<ProjectionSpec<'a>>,
    pub collation: Option<&'a Document>,
}

impl<'a> PlanContext<'a> {
    pub fn new(database: &'a str, collection: &'a str, query: &'a Query) -> Self {
        Self {
            database,
            collection,
            query,
            batch_size: None,
            limit: None,
            skip: 0,
            sort: None,
            projection: None,
            collation: None,
        }
    }

    pub fn format(self) -> Result<Vec<u8>> {
        self.with_message(b"planner returned error")
    }

    pub(crate) fn format_indexed(
        self,
        tx: &mut crate::storage::DocumentTransaction<'_>,
        attempted: Box<[bson::FieldName]>,
    ) -> Result<Vec<u8>> {
        self.for_planner(tx, attempted, false)
    }

    pub(crate) fn format_count(
        self,
        tx: &mut crate::storage::DocumentTransaction<'_>,
        attempted: Box<[bson::FieldName]>,
    ) -> Result<Vec<u8>> {
        // Direct count folds singleton lists before binding an inherited locale.
        let before_default = self.collation.is_none();
        self.for_planner(tx, attempted, before_default)
    }

    fn for_planner(
        self,
        tx: &mut crate::storage::DocumentTransaction<'_>,
        attempted: Box<[bson::FieldName]>,
        before_default: bool,
    ) -> Result<Vec<u8>> {
        let membership = Membership {
            mismatches: tx.mismatched_indexes(self.database, self.collection)?,
            attempted,
            before_default,
        };
        self.render(b"planner returned error", &membership)
    }

    pub(crate) fn with_message(self, message: &[u8]) -> Result<Vec<u8>> {
        self.render(message, &Membership::default())
    }

    fn render(self, message: &[u8], membership: &Membership) -> Result<Vec<u8>> {
        let mut output = format!(
            "error processing query: ns={}.{}",
            self.database, self.collection
        )
        .into_bytes();
        if let Some(batch) = self.batch_size {
            output.extend_from_slice(format!(" batchSize={batch}").as_bytes());
        }
        if let Some(limit) = self.limit {
            output.extend_from_slice(format!(" limit={limit}").as_bytes());
        }
        if self.skip != 0 {
            output.extend_from_slice(format!(" skip={}", self.skip).as_bytes());
        }
        output.extend_from_slice(b"Tree: ");
        let root = self.query.root.clone().normalize();
        expression(&root, Some(membership))?.write(&mut output, 0);
        output.extend_from_slice(b"Sort: ");
        if let Some(sort) = self.sort {
            bson_text::document(&mut output, sort)?;
        } else {
            output.extend_from_slice(b"{}");
        }
        output.extend_from_slice(b"\nProj: ");
        match self.projection {
            Some(ProjectionSpec::Bson(spec)) => bson_text::document(&mut output, spec)?,
            Some(ProjectionSpec::Shared(value)) => bson_text::shared(&mut output, value, false)?,
            None => output.extend_from_slice(b"{}"),
        }
        output.push(b'\n');
        if let Some(collation) = self.collation {
            output.extend_from_slice(b"Collation: ");
            bson_text::document(&mut output, collation)?;
            output.push(b'\n');
        }
        output.push(b' ');
        output.extend_from_slice(message);
        Ok(output)
    }
}

/// A mismatched index forces the planner to examine sorted membership
/// bounds before a bad hint is rejected. Other paths retain the input list.
/// Partial filter equivalence always uses the canonical representation.
#[derive(Default)]
struct Membership {
    mismatches: Vec<Document>,
    attempted: Box<[bson::FieldName]>,
    before_default: bool,
}

impl Membership {
    fn ordered(&self, path: &[u8], value: &Condition) -> Result<bool> {
        let field = bson::FieldName::from(path);
        if self.attempted.binary_search(&field).is_ok() {
            return Ok(true);
        }
        for index in &self.mismatches {
            if index
                .get_document("key")
                .is_ok_and(|key| key.contains_key(&field))
            {
                return Ok(true);
            }
            if let Some(pattern) = crate::wildcard::Pattern::new(index)? {
                if pattern.includes(&field.split('.').collect::<Vec<_>>())
                    && super::wildcard::admissible(value, false)
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

struct Node {
    kind: u8,
    path: Option<bson::FieldName>,
    text: Vec<u8>,
    children: Vec<Node>,
    identity: Option<Vec<u8>>,
    rewrite: Option<(bson::FieldName, String, Value)>,
}

impl Node {
    fn leaf(
        kind: u8,
        path: Option<bson::FieldName>,
        text: Vec<u8>,
        identity: Option<Vec<u8>>,
    ) -> Self {
        Self {
            kind,
            path,
            text,
            children: Vec::new(),
            identity,
            rewrite: None,
        }
    }

    fn logical(kind: u8, children: Vec<Node>) -> Self {
        let mut flat = Vec::new();
        for child in children {
            if kind < 2 && child.kind == kind {
                flat.extend(child.children);
            } else {
                flat.push(child);
            }
        }
        let truth = |node: &Self| node.kind == 0 && node.children.is_empty();
        if kind == 0 && flat.iter().any(|node| node.kind == 41)
            || kind == 2 && flat.iter().any(truth)
        {
            return never();
        }
        if kind == 1 && flat.iter().any(truth) {
            return Self::logical(0, Vec::new());
        }
        if kind == 1 || kind == 2 {
            flat.retain(|node| node.kind != 41);
            if flat.is_empty() {
                return if kind == 1 {
                    never()
                } else {
                    Self::logical(0, Vec::new())
                };
            }
        }
        flat.sort_by(Self::order);
        let mut seen = BTreeSet::new();
        flat.retain(|node| {
            node.identity.as_ref().is_none_or(|identity| {
                seen.insert((node.kind, node.path.clone(), identity.clone()))
            })
        });
        if kind < 2 && flat.len() == 1 {
            return flat.pop().unwrap();
        }
        let kind = if kind == 2 && flat.len() == 1 {
            21
        } else {
            kind
        };
        let text = match kind {
            0 => "$and",
            1 => "$or",
            2 => "$nor",
            _ => "$not",
        };
        let mut identity = vec![kind];
        let complete = flat.iter().all(|child| {
            if let Some(bytes) = &child.identity {
                identity.push(child.kind);
                let path = child
                    .path
                    .as_ref()
                    .map(bson::FieldName::as_bytes)
                    .unwrap_or(b"");
                identity.extend_from_slice(&(path.len() as u64).to_le_bytes());
                identity.extend_from_slice(path);
                identity.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
                identity.extend_from_slice(bytes);
                true
            } else {
                false
            }
        });
        Self {
            kind,
            path: None,
            text: text.as_bytes().to_vec(),
            children: flat,
            identity: complete.then_some(identity),
            rewrite: None,
        }
    }

    fn order(&self, other: &Self) -> Ordering {
        self.kind
            .cmp(&other.kind)
            .then_with(|| self.path.cmp(&other.path))
            .then_with(|| {
                for (left, right) in self.children.iter().zip(&other.children) {
                    let order = left.order(right);
                    if order != Ordering::Equal {
                        return order;
                    }
                }
                self.children.len().cmp(&other.children.len())
            })
    }

    fn write(&self, output: &mut Vec<u8>, depth: usize) {
        output.resize(output.len() + 4 * depth, b' ');
        // GEO displays the original object including the path.
        if let Some(path) = self
            .path
            .as_ref()
            .filter(|_| !matches!(self.kind, GEO | NEAR))
        {
            output.extend_from_slice(path.as_bytes());
            output.push(b' ');
        }
        output.extend_from_slice(&self.text);
        output.push(b'\n');
        for child in &self.children {
            child.write(output, depth + 1);
        }
    }
}

fn expression(value: &Expression, membership: Option<&Membership>) -> Result<Node> {
    Ok(match value {
        Expression::Or(children) => {
            let mut groups: BTreeMap<_, Vec<Condition>> = BTreeMap::new();
            let mut nodes = Vec::new();
            for child in children {
                if let Expression::Field(path, predicate) = child {
                    if predicate.can_join_membership() {
                        groups
                            .entry(path.join_names("."))
                            .or_default()
                            .push(predicate.clone());
                        continue;
                    }
                }
                nodes.push(expression(child, membership)?);
            }
            for (path, mut predicates) in groups {
                nodes.push(if predicates.len() == 1 {
                    condition(&path, &predicates.pop().unwrap(), membership)?
                } else {
                    condition(&path, &Condition::In(predicates), membership)?
                });
            }
            Node::logical(1, nodes)
        }
        Expression::And(children) | Expression::Nor(children) => {
            let kind = match value {
                Expression::And(_) => 0,
                Expression::Or(_) => 1,
                _ => 2,
            };
            Node::logical(
                kind,
                children
                    .iter()
                    .map(|child| expression(child, membership))
                    .collect::<Result<_>>()?,
            )
        }
        Expression::Field(path, value) => condition(path.join_names("."), value, membership)?,
        Expression::Always(true) => Node::logical(0, Vec::new()),
        Expression::Always(false) => never(),
        Expression::Text(request) => Node::leaf(43, None, request.diagnostic(), None),
        Expression::Where(body) => {
            Node::leaf(42, None, format!("$where {body}").into_bytes(), None)
        }
        Expression::Schema(schema) => {
            let mut text = b"$jsonSchema ".to_vec();
            crate::bson_diagnostic::value(&mut text, &Bson::Document(schema.source().clone()))?;
            Node::leaf(44, None, text, None)
        }
        Expression::Computed(value) => {
            let serialized = value.serialize_for_plan()?;
            let mut text = b"$expr ".to_vec();
            bson_text::shared(&mut text, &serialized, true)?;
            let node = Node::leaf(40, None, text, None);
            match rewritten_comparison(&serialized)? {
                Some(rewrite) => Node::logical(0, vec![node, rewrite]),
                None => node,
            }
        }
    })
}

fn never() -> Node {
    Node::leaf(41, None, b"$alwaysFalse: 1".to_vec(), Some(vec![41]))
}

fn condition(
    path: impl AsRef<[u8]>,
    value: &Condition,
    membership: Option<&Membership>,
) -> Result<Node> {
    let path = path.as_ref();
    let mut text = Vec::new();
    match value {
        Condition::And(children) => {
            return Ok(Node::logical(
                0,
                children
                    .iter()
                    .map(|child| condition(path, child, membership))
                    .collect::<Result<_>>()?,
            ))
        }
        Condition::Not(child) => {
            return Ok(Node::logical(21, vec![condition(path, child, membership)?]))
        }
        Condition::Never => return Ok(never()),
        Condition::Internal(op, value) => {
            text.extend_from_slice(op.internal_name().as_bytes());
            text.push(b' ');
            bson_text::value(&mut text, value)?;
        }
        Condition::Compare(operator, value) => {
            text.extend_from_slice(match operator {
                Comparison::Eq => b"$eq ",
                Comparison::Lt => b"$lt ",
                Comparison::Lte => b"$lte ",
                Comparison::Gt => b"$gt ",
                Comparison::Gte => b"$gte ",
            });
            bson_text::value(&mut text, value)?;
        }
        Condition::In(children) => {
            if children.is_empty() {
                return Ok(never());
            }
            if children.len() == 1 {
                return condition(path, &children[0], membership);
            }
            if let Condition::Compare(Comparison::Eq, first) = &children[0] {
                let _binary = membership
                    .is_some_and(|m| m.before_default)
                    .then(|| crate::collation::Collation::default().enter());
                let mut single = true;
                for child in &children[1..] {
                    single &= match child {
                        Condition::Compare(Comparison::Eq, value) => {
                            crate::compare::compare(first, value)? == Ordering::Equal
                        }
                        _ => false,
                    };
                    if !single {
                        break;
                    }
                }
                if single {
                    return condition(path, &children[0], membership);
                }
            }
            text.extend_from_slice(b"$in [");
            if !children
                .iter()
                .any(|child| matches!(child, Condition::Compare(_, _)))
            {
                text.push(b' ');
            }
            let sorted = match membership {
                Some(context) => context.ordered(path, value)?,
                None => true,
            };
            let mut values = BTreeMap::new();
            for child in children {
                if let Condition::Compare(_, value) = child {
                    if sorted {
                        values.entry(crate::collation::key(value)?).or_insert(value);
                    } else {
                        text.push(b' ');
                        bson_text::value(&mut text, value)?;
                    }
                }
            }
            for value in values.into_values() {
                text.push(b' ');
                bson_text::value(&mut text, value)?;
            }
            for child in children {
                if let Condition::Regex(regex) = child {
                    regex.diagnostic(&mut text);
                    text.push(b' ');
                }
            }
            text.push(b']');
        }
        Condition::Regex(regex) => {
            text.extend_from_slice(b"regex ");
            regex.diagnostic(&mut text);
        }
        Condition::Exists => text.extend_from_slice(b"exists"),
        Condition::Types(types) => {
            text.extend_from_slice(b"$type: ");
            bson_text::document(&mut text, &types.diagnostic())?;
        }
        Condition::Modulo(modulo) => modulo.diagnostic(&mut text),
        Condition::Near(near) => near.diagnostic(path, &mut text),
        Condition::Bits(bits) => bits.diagnostic(&mut text),
        Condition::Geo(predicate) if predicate.bucket => {
            bson_text::document(&mut text, &predicate.source)?;
        }
        Condition::Geo(predicate) => {
            text.extend_from_slice(b"GEO raw = { ");
            text.extend_from_slice(path);
            text.extend_from_slice(b": ");
            bson_text::document(&mut text, &predicate.source)?;
            text.extend_from_slice(b" }");
        }
        Condition::Size(size) => text.extend_from_slice(format!("$size : {size}").as_bytes()),
        Condition::ElemObject(child) => {
            let mut node = Node::leaf(5, Some(path.into()), b"$elemMatch (obj)".to_vec(), None);
            node.children
                .push(expression(&child.clone().normalize(), membership)?);
            return Ok(node);
        }
        Condition::ElemValue(child) => {
            let mut node = Node::leaf(6, Some(path.into()), b"$elemMatch (value)".to_vec(), None);
            let child = condition("", child, membership)?;
            node.children = if child.kind == 0 {
                child.children
            } else {
                vec![child]
            };
            return Ok(node);
        }
    }
    Ok(Node::leaf(
        3 + value.position_order(),
        Some(path.into()),
        text,
        super::secondary_assignments::predicate_identity(value)?,
    ))
}

pub(super) fn rewritten_bson(value: &Value) -> Result<Option<Document>> {
    fn serialize(node: &Node) -> Result<Option<Document>> {
        if let Some((path, operator, value)) = &node.rewrite {
            return Ok(Some(
                bson::doc! {path.clone():{operator.clone():value.materialize(crate::MAX_BSON_BYTES)?}},
            ));
        }
        let operator = match node.kind {
            0 => "$and",
            1 => "$or",
            _ => return Ok(None),
        };
        let mut children = Vec::new();
        for child in &node.children {
            let Some(child) = serialize(child)? else {
                return Ok(None);
            };
            children.push(child);
        }
        Ok((!children.is_empty()).then(|| bson::doc! {operator:children}))
    }
    match rewritten_comparison(value)? {
        Some(node) => serialize(&node),
        None => Ok(None),
    }
}

fn rewritten_comparison(value: &Value) -> Result<Option<Node>> {
    let Data::Object { fields, .. } = value.data() else {
        return Ok(None);
    };
    let [(operator, operands)] = fields.as_slice() else {
        return Ok(None);
    };
    let Data::Array(parts) = operands.data() else {
        return Ok(None);
    };
    if matches!(operator.as_str(), Some("$and") | Some("$or")) {
        let mut children = Vec::new();
        for part in parts {
            match rewritten_comparison(part)? {
                Some(child) => children.push(child),
                None if operator == "$or" => return Ok(None),
                None => (),
            }
        }
        return Ok(
            (!children.is_empty()).then(|| Node::logical(u8::from(operator == "$or"), children))
        );
    }
    let [left, right] = parts.as_slice() else {
        return Ok(None);
    };
    let (field, constant, reverse) = if left
        .scalar()
        .and_then(Bson::as_string_bytes)
        .is_some_and(|name| name.starts_with(b"$") && !name.starts_with(b"$$"))
    {
        (left, right.get("$const"), false)
    } else {
        (right, left.get("$const"), true)
    };
    let Some(constant) = constant else {
        return Ok(None);
    };
    if matches!(
        constant.data(),
        Data::Array(_) | Data::Missing | Data::Scalar(Bson::Undefined)
    ) {
        return Ok(None);
    }
    let Some(field) = field.scalar().and_then(Bson::as_string_bytes) else {
        return Ok(None);
    };
    let Some(path) = field
        .strip_prefix(b"$")
        .filter(|path| !path.starts_with(b"$") && !path.is_empty())
    else {
        return Ok(None);
    };
    let name = match (operator.as_str(), reverse) {
        (Some("$eq"), _) => "Eq",
        (Some("$gt"), false) | (Some("$lt"), true) => "Gt",
        (Some("$gte"), false) | (Some("$lte"), true) => "Gte",
        (Some("$lt"), false) | (Some("$gt"), true) => "Lt",
        (Some("$lte"), false) | (Some("$gte"), true) => "Lte",
        _ => return Ok(None),
    };
    let mut text = format!("$_internalExpr{name} ").into_bytes();
    bson_text::shared_element(&mut text, constant)?;
    let mut node = Node::leaf(50, Some(path.into()), text, None);
    node.rewrite = Some((
        path.into(),
        format!("$_internalExpr{name}"),
        constant.clone(),
    ));
    Ok(Some(node))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_false_expressions_retain_reference_plan_nodes() {
        let mut count = 0;
        for line in include_str!("../tests/fixtures/query_constant_false.tsv")
            .lines()
            .filter(|line| !line.starts_with('#') && !line.is_empty())
        {
            let (number, text) = line.split_once('\t').unwrap();
            let bytes: Vec<_> = text
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect();
            let fixture = crate::codec::decode(&bytes).unwrap();
            let query = Query::parse(fixture.get_document("query").unwrap()).unwrap();
            assert_eq!(
                PlanContext::new("query_constant_false", "rows", &query)
                    .format()
                    .unwrap(),
                fixture.get_str("expected").unwrap().as_bytes(),
                "case {number}"
            );
            count += 1;
        }
        assert_eq!(count, 56);
    }
}
