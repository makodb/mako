//! Wildcard key patterns add a path column before the indexed value.
//! The catalog stores the original projection, including BSON numeric types.
use crate::error::{Error, Result};
use bson::{Bson, Document, FieldName, FieldPath};
use std::collections::BTreeMap;

mod keys;

pub(crate) type Paths = std::collections::BTreeSet<FieldName>;

pub(crate) fn field(name: &FieldName) -> bool {
    name == "$**" || name.ends_with(".$**")
}

pub(crate) fn is_wildcard(spec: &Document) -> bool {
    spec.get_document("key").is_ok_and(|key| {
        key.iter()
            .any(|(name, kind)| field(name) && kind.as_str().is_none())
    })
}

pub(crate) fn check_option(input: &Document, value: &Bson) -> Result<()> {
    if !is_wildcard(input) {
        return Err(Error::bad_value(
            "The field 'wildcardProjection' is only allowed in 'wildcard' indexes",
        ));
    }
    let projection = value.as_document().ok_or_else(|| {
        Error::new(
            14,
            "TypeMismatch",
            format!(
                "The field 'wildcardProjection' must be a non-empty object, but got {}",
                crate::command::bson_type_name(value)
            ),
        )
    })?;
    if !input
        .get_document("key")
        .is_ok_and(|key| key.contains_key("$**"))
    {
        return Err(Error::new(
            9,
            "FailedToParse",
            r#"The field 'wildcardProjection' is only allowed when 'key' is {"$**": ±1} or {"$**": "columnstore"}"#,
        ));
    }
    if projection.is_empty() {
        return Err(Error::new(
            9,
            "FailedToParse",
            "The 'wildcardProjection' field can't be an empty object",
        ));
    }
    Ok(())
}

fn cannot_create(message: impl Into<String>) -> Error {
    Error::new(67, "CannotCreateIndex", message)
}

pub(crate) fn validate(input: &Document, key: &Document, version: i32) -> Result<()> {
    if !is_wildcard(input) {
        return Ok(());
    }
    if version == 1 {
        return Err(cannot_create(
            "Index type 'wildcard' is not allowed with index version v: 1",
        ));
    }
    let projection = input.get_document("wildcardProjection").ok();
    if key.len() > 1 {
        compound(key, projection)?;
    }
    if let Some(projection) = projection {
        Selection::parse(projection).map_err(|error| {
            error.with_context("Failed to parse projection: wildcardProjection")
        })?;
    }
    Ok(())
}

pub(crate) fn options(input: &Document, normalized: &Document) -> Result<()> {
    if !is_wildcard(normalized) {
        return Ok(());
    }
    let ttl = "expireAfterSeconds";
    let Some(option) = ["sparse", "unique", ttl].into_iter().find(|name| {
        normalized.get_bool(name).unwrap_or(false) || *name == ttl && input.contains_key(ttl)
    }) else {
        return Ok(());
    };
    let mut error = cannot_create(format!(
        "Index type 'wildcard' does not support the '{option}' option"
    ));
    if option == ttl {
        error = error.with_context("cannot make a TTL index");
    }
    let mut context = input.clone();
    if let Some(seconds) = input.get(ttl) {
        context.insert(
            ttl,
            crate::index_spec::expiration(seconds).unwrap_or(i32::MAX),
        );
    }
    context.remove("collation");
    if !context.contains_key("v") {
        context.insert("v", 2);
    }
    Err(crate::index_spec::specification_context(&context, error))
}

fn under(path: &FieldName, ancestor: &FieldName) -> bool {
    path == ancestor
        || path
            .as_bytes()
            .strip_prefix(ancestor.as_bytes())
            .is_some_and(|tail| tail.starts_with(b"."))
}

fn enabled(value: &Bson) -> bool {
    match value {
        Bson::Boolean(flag) => *flag,
        _ => !matches!(
            crate::compare::compare(value, &Bson::Int32(0)),
            Ok(std::cmp::Ordering::Equal)
        ),
    }
}

fn compound(key: &Document, projection: Option<&Document>) -> Result<()> {
    let mut wild = key.keys().filter(|name| field(name));
    let name = wild.next().expect("wildcard pattern");
    if wild.next().is_some() {
        return Err(Error::new(
            7246201,
            "Location7246201",
            "Index Key can contain only one wildcard index field",
        ));
    }
    let regular = key.keys().filter(|n| *n != name);
    let Some(projection) = projection else {
        if name == "$**" {
            return Err(cannot_create("Compound wildcard indexes on all fields must also specify 'wildcardProjection' option"));
        }
        let prefix = FieldName::from(&name.as_bytes()[..name.len() - 4]);
        for path in regular {
            if under(path, &prefix) {
                return Err(Error::new(7246204,"Location7246204",format!(
                    "A wildcard index field should not overlap with and index key fields if wildcard projection is empty, however '{path}' is overlapping with the wildcard index field."
                )));
            }
        }
        return Ok(());
    };
    // The compound check precedes parsing nested projections and compares
    // the top-level BSON field names, including dotted path components.
    let mut paths: Vec<_> = projection.keys().collect();
    paths.sort_unstable();
    let mut mode = None;
    for (i, path) in paths.iter().enumerate() {
        if i > 0 && under(path, paths[i - 1]) {
            return Err(Error::new(7246200,"Location7246200",format!(
                "Fields in Wildcard Projection cannot overlap, however '{}' is overlapped with '{path}",paths[i-1]
            )));
        }
        if *path != "_id" {
            let include = enabled(projection.get(*path).unwrap());
            if mode.replace(include).is_some_and(|m| m != include) {
                return Err(Error::new(7246211,"Location7246211","The wildcardProjection cannot combine inclusion and exclusion statements, with the exception that _id may be excluded for inclusion projections and included for exclusion projections"));
            }
        }
    }
    let include = mode.unwrap_or_else(|| enabled(projection.get("_id").unwrap()));
    // An _id exception is deliberately outside the set of paths used
    // to prove that a regular term is excluded from the wildcard.
    paths.retain(|p| enabled(projection.get(*p).unwrap()) == include);
    for path in regular {
        if let Some(overlap) = paths.iter().find(|p| under(path, p)) {
            if include {
                return Err(Error::new(7246208,"Location7246208",format!(
                    "Index Key and Wildcard Projection cannot contain overlapping fields, however '{path}' index field is overlapping with '{overlap}' wildcardProjection path"
                )));
            }
        } else if !include {
            let msg=format!("wildcardProjection paths must exclude all regular index fields, however '{path}'is not excluded");
            return Err(if paths.iter().any(|p| *p > path) {
                Error::new(7246209, "Location7246209", msg)
            } else {
                Error::new(7246210, "Location7246210", msg)
            });
        }
    }
    Ok(())
}

#[derive(Default, PartialEq, Eq)]
struct Node {
    children: BTreeMap<FieldName, Node>,
    flag: Option<bool>,
}

#[derive(Default, PartialEq, Eq)]
struct Selection {
    root: Node,
    include: bool,
}

impl Selection {
    fn parse(projection: &Document) -> Result<Self> {
        let mut root = Node::default();
        let mut mode = None;
        root.parse(projection, &[], &mut mode)?;
        let id = root.children.entry("_id".into()).or_default();
        if id.children.is_empty() {
            id.flag.get_or_insert(false);
        }
        let include = mode.unwrap_or(id.flag == Some(true));
        Ok(Self { root, include })
    }

    fn for_index(name: &FieldName, spec: &Document) -> Result<Self> {
        if name == "$**" {
            return Self::parse(
                spec.get_document("wildcardProjection")
                    .unwrap_or(&Document::new()),
            );
        }
        let mut root = Node::default();
        let mut node = &mut root;
        for part in name.split('.').take_while(|p| p != "$**") {
            node = node.children.entry(part).or_default();
        }
        node.flag = Some(true);
        Ok(Self {
            root,
            include: true,
        })
    }
}

impl Node {
    fn parse(
        &mut self,
        doc: &Document,
        parent: &[FieldName],
        mode: &mut Option<bool>,
    ) -> Result<()> {
        for (name, value) in doc {
            if name.ends_with(".$") {
                return Err(Error::new(
                    31324,
                    "Location31324",
                    "Cannot use positional projection in aggregation projection",
                ));
            }
            let mut path = parent.to_vec();
            path.extend(crate::expression::field_path(name)?);
            if path.len() > 200 {
                return Err(Error::new(
                    15,
                    "Overflow",
                    "field path exceeds nesting limit",
                ));
            }
            if let Bson::Document(sub) = value {
                if sub.is_empty() {
                    return Err(Error::new(
                        51270,
                        "Location51270",
                        format!("Invalid empty sub-projection: {name}"),
                    ));
                }
                let first = sub.keys().next().unwrap();
                if !first.starts_with('$') {
                    self.parse(sub, &path, mode)?;
                    continue;
                }
                if first == "$elemMatch" {
                    return Err(Error::new(
                        168,
                        "InvalidPipelineOperator",
                        "Cannot use $elemMatch in this context",
                    ));
                }
                if !first
                    .as_str()
                    .is_some_and(crate::aggregation_names::expression)
                {
                    return Err(Error::new(
                        31325,
                        "Location31325",
                        format!("Unknown expression {first}"),
                    ));
                }
            }
            if !matches!(
                value,
                Bson::Boolean(_)
                    | Bson::Int32(_)
                    | Bson::Int64(_)
                    | Bson::Double(_)
                    | Bson::Decimal128(_)
            ) {
                return Err(Error::new(51271,"Location51271","Bad projection specification, cannot use computed fields when parsing a spec in kBanComputedFields mode"));
            }
            let mut node = &mut *self;
            for (i, part) in path.iter().enumerate() {
                if node.flag.is_some() {
                    return Err(Error::new(
                        31249,
                        "Location31249",
                        format!(
                            "Path collision at {} remaining portion {}",
                            path.join_names("."),
                            path[i..].join_names(".")
                        ),
                    ));
                }
                node = node.children.entry(part.clone()).or_default();
            }
            let include = enabled(value);
            if !node.children.is_empty() || node.flag.replace(include).is_some() {
                return Err(Error::new(
                    31250,
                    "Location31250",
                    format!("Path collision at {}", path.join_names(".")),
                ));
            }
            if path.as_slice() != ["_id"] && mode.replace(include).is_some_and(|m| m != include) {
                return Err(if include {
                    Error::new(
                        31253,
                        "Location31253",
                        format!("Cannot do inclusion on field {name} in exclusion projection"),
                    )
                } else {
                    Error::new(
                        31254,
                        "Location31254",
                        format!("Cannot do exclusion on field {name} in inclusion projection"),
                    )
                });
            }
        }
        Ok(())
    }
}

pub(crate) fn same_projection(left: &Document, right: &Document) -> Result<bool> {
    let parse = |spec: &Document| {
        Selection::parse(
            spec.get_document("wildcardProjection")
                .unwrap_or(&Document::new()),
        )
    };
    if left.contains_key("wildcardProjection") || right.contains_key("wildcardProjection") {
        return Ok(parse(left)? == parse(right)?);
    }
    Ok(true)
}

pub(crate) struct Pattern {
    pub(crate) position: usize,
    selection: Selection,
}

impl Pattern {
    pub(crate) fn includes(&self, path: &[FieldName]) -> bool {
        let mut node = &self.selection.root;
        for part in path {
            let Some(child) = node.children.get(part) else {
                return !self.selection.include;
            };
            if let Some(flag) = child.flag {
                return flag;
            }
            node = child;
        }
        !self.selection.include
    }

    pub(crate) fn new(spec: &Document) -> Result<Option<Self>> {
        if !is_wildcard(spec) {
            return Ok(None);
        }
        let (position, name) = spec
            .get_document("key")
            .unwrap()
            .keys()
            .enumerate()
            .find(|(_, n)| field(n))
            .unwrap();
        Ok(Some(Self {
            position,
            selection: Selection::for_index(name, spec)?,
        }))
    }
}
