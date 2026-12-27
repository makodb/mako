//! Partial filters are checked before predicate folding. Their diagnostics keep
//! explicit logical nodes and the original order of predicates.
use super::*;

impl Query {
    pub fn parse_partial(document: &Document) -> Result<Self> {
        Self::from_root(document, parse_expression(document, 0, ParseMode::Partial)?)
    }

    pub fn validate_partial(&self) -> Result<()> {
        check(&raw_expression(&self.root)?, 0)
    }

    pub(crate) fn describe_partial(&self, out: &mut Vec<u8>) -> Result<()> {
        raw_expression(&self.root)?.write(out, 0);
        Ok(())
    }

    pub fn partial_equivalent(left: &Document, right: &Document) -> Result<bool> {
        let left = Self::parse_partial(left)?;
        let right = Self::parse_partial(right)?;
        let left = expression(&left.root.normalize(), None)?;
        let right = expression(&right.root.normalize(), None)?;
        Ok(left.kind == right.kind
            && left.path == right.path
            && left.identity.is_some()
            && left.identity == right.identity)
    }
}

fn check(node: &Node, depth: usize) -> Result<()> {
    if depth >= 4 {
        return Err(Error::new(
            67,
            "CannotCreateIndex",
            "partialFilterExpression depth may not exceed 4",
        ));
    }
    match node.kind {
        0 | 1 => {
            for child in &node.children {
                check(child, depth + 1)?;
            }
            Ok(())
        }
        // Comparison, existence, membership, geographic and BSON type predicates.
        8..=12 | 15 | 16 | GEO | 23 | 50..=54 => Ok(()),
        _ => {
            let mut message = b"Expression not supported in partial index: ".to_vec();
            node.write(&mut message, 0);
            Err(Error::from_bytes(67, "CannotCreateIndex", message))
        }
    }
}

fn logical(kind: u8, text: &[u8], children: Vec<Node>) -> Node {
    let mut node = Node::leaf(kind, None, text.to_vec(), None);
    node.children = children;
    node
}

fn raw_expression(value: &Expression) -> Result<Node> {
    Ok(match value {
        Expression::And(children) | Expression::Or(children) | Expression::Nor(children) => {
            let (kind, text): (u8, &[u8]) = match value {
                Expression::And(_) => (0, b"$and"),
                Expression::Or(_) => (1, b"$or"),
                _ => (2, b"$nor"),
            };
            logical(
                kind,
                text,
                children.iter().map(raw_expression).collect::<Result<_>>()?,
            )
        }
        Expression::Field(path, value) => {
            // parse_operators supplies an implicit field conjunction; explicit
            // $not and $all conjunctions below it remain in the raw tree.
            let value = match value {
                Condition::And(children) if children.len() == 1 => &children[0],
                value => value,
            };
            raw_condition(path.join_names("."), value)?
        }
        Expression::Always(true) => Node::leaf(42, None, b"$alwaysTrue: 1".to_vec(), None),
        _ => expression(value, None)?,
    })
}

fn raw_condition(path: impl AsRef<[u8]>, value: &Condition) -> Result<Node> {
    let path = path.as_ref();
    Ok(match value {
        Condition::And(children) => logical(
            0,
            b"$and",
            children
                .iter()
                .map(|child| raw_condition(path, child))
                .collect::<Result<_>>()?,
        ),
        Condition::Not(child) => logical(21, b"$not", vec![raw_condition(path, child)?]),
        Condition::In(children) => {
            let mut text = b"$in [".to_vec();
            if !children
                .iter()
                .any(|child| matches!(child, Condition::Compare(_, _)))
            {
                text.push(b' ');
            }
            for child in children {
                if let Condition::Compare(_, value) = child {
                    text.push(b' ');
                    bson_text::value(&mut text, value)?;
                }
            }
            for child in children {
                if let Condition::Regex(regex) = child {
                    regex.diagnostic(&mut text);
                    text.push(b' ');
                }
            }
            text.push(b']');
            Node::leaf(16, Some(path.into()), text, None)
        }
        Condition::ElemObject(child) => {
            let mut node = Node::leaf(5, Some(path.into()), b"$elemMatch (obj)".to_vec(), None);
            node.children.push(raw_expression(child)?);
            node
        }
        Condition::ElemValue(child) => {
            let mut node = Node::leaf(6, Some(path.into()), b"$elemMatch (value)".to_vec(), None);
            let child = raw_condition("", child)?;
            node.children = if child.kind == 0 {
                child.children
            } else {
                vec![child]
            };
            node
        }
        _ => condition(path, value, None)?,
    })
}
