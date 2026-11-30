//! Parsed document updates. Mutations build a new document before storage writes.
use crate::{
    arithmetic::{self, Arithmetic},
    codec,
    compare::compare,
    error::{Error, Result},
    key::validate_id,
    query::Query,
    MAX_BSON_BYTES,
};
use bson::{doc, oid::ObjectId, Bson, Document};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
};

pub(crate) struct Applied {
    pub document: Document,
    pub modified: bool,
}

pub(crate) enum Update {
    Replacement(Document),
    Fields(Vec<Mutation>),
}

pub(crate) struct Mutation {
    path: Vec<String>,
    action: Action,
}

enum Action {
    Set(Bson),
    SetOnInsert(Bson),
    Unset,
    Arithmetic(Arithmetic, Bson),
    Compare(Ordering, Bson),
}

#[derive(Default)]
struct Paths {
    end: bool,
    children: BTreeMap<String, Paths>,
}

impl Paths {
    fn insert(&mut self, path: &[String]) -> bool {
        if self.end {
            return false;
        }
        if path.is_empty() {
            self.end = true;
            return self.children.is_empty();
        }
        self.children
            .entry(path[0].clone())
            .or_default()
            .insert(&path[1..])
    }
}

impl Update {
    pub fn parse(value: &Bson, multi: bool) -> Result<Self> {
        let document = match value {
            Bson::Document(document) => document,
            Bson::Array(_) => {
                return Err(Error::unsupported("update pipelines are not implemented"))
            }
            _ => return Err(parse_error("update must be a document or pipeline")),
        };
        if !document
            .keys()
            .next()
            .is_some_and(|key| key.starts_with('$'))
        {
            if multi {
                return Err(parse_error("multi update cannot replace documents"));
            }
            return Ok(Self::Replacement(document.clone()));
        }
        let mut paths = Paths::default();
        let mut mutations = Vec::new();
        for (operator, operand) in document {
            match operator.as_str() {
                "$set" | "$unset" | "$setOnInsert" | "$inc" | "$mul" | "$min" | "$max" => (),
                "$rename" | "$currentDate" | "$push" | "$pop" | "$pull" | "$pullAll"
                | "$addToSet" | "$bit" => {
                    return Err(Error::unsupported(format!(
                        "update operator {operator} is not implemented"
                    )))
                }
                _ => return Err(parse_error(format!("unknown update modifier: {operator}"))),
            }
            let fields = operand
                .as_document()
                .ok_or_else(|| parse_error("update modifier needs an object"))?;
            for (name, value) in fields {
                let path = update_path(name)?;
                if !paths.insert(&path) {
                    return Err(conflict());
                }
                let action = match operator.as_str() {
                    "$set" => Action::Set(value.clone()),
                    "$setOnInsert" => Action::SetOnInsert(value.clone()),
                    "$inc" | "$mul" => {
                        arithmetic::validate(value)?;
                        Action::Arithmetic(
                            if operator == "$inc" {
                                Arithmetic::Add
                            } else {
                                Arithmetic::Multiply
                            },
                            value.clone(),
                        )
                    }
                    "$min" => Action::Compare(Ordering::Greater, value.clone()),
                    "$max" => Action::Compare(Ordering::Less, value.clone()),
                    _ => Action::Unset,
                };
                mutations.push(Mutation { path, action });
            }
        }
        mutations.sort_by(|left, right| path_order(&left.path, &right.path));
        Ok(Self::Fields(mutations))
    }

    pub fn seed(&self, query: &Query) -> Result<Document> {
        let mut output = Bson::Document(Document::new());
        let mut paths = Paths::default();
        for (path, value) in query.equalities() {
            if matches!(self, Self::Replacement(_)) {
                if path[0] != "_id" {
                    continue;
                }
                if path.len() != 1 {
                    return Err(Error::new(
                        111,
                        "NotExactValueField",
                        "replacement upsert requires an exact _id equality",
                    ));
                }
            }
            if path.iter().any(String::is_empty) {
                return Err(Error::new(
                    56,
                    "EmptyFieldName",
                    "upsert query contains an empty path component",
                ));
            }
            if !paths.insert(path) {
                return Err(Error::new(
                    54,
                    "NotSingleValueField",
                    "cannot infer conflicting query equality fields",
                ));
            }
            mutate(&mut output, path, &Action::Set(value.clone()))?;
        }
        let Bson::Document(output) = output else {
            unreachable!()
        };
        Ok(output)
    }

    pub fn apply(&self, old: &Document, query: &Query, inserting: bool) -> Result<Applied> {
        let old_id = old.get("_id");
        let mut forced_roots = BTreeSet::new();
        let mut output = match self {
            Self::Replacement(replacement) => {
                let mut output = replacement.clone();
                if !output.contains_key("_id") {
                    if let Some(id) = old_id {
                        output.insert("_id", id.clone());
                    }
                }
                if let Some(id) = output.get("_id") {
                    validate_id(id)?;
                    if let Some(old_id) = old_id {
                        if compare(id, old_id)? != Ordering::Equal {
                            return Err(immutable());
                        }
                    }
                }
                output
            }
            Self::Fields(mutations) => {
                let positional = mutations
                    .iter()
                    .any(|mutation| mutation.path.iter().any(|part| part == "$"));
                let index = if positional {
                    Some(
                        query
                            .position(old)?
                            .ok_or_else(|| {
                                Error::bad_value("positional update has no matching array element")
                            })?
                            .to_string(),
                    )
                } else {
                    None
                };
                let mut output = Bson::Document(old.clone());
                let mut resolved = Vec::new();
                let mut paths = Paths::default();
                for mutation in mutations {
                    let path = mutation
                        .path
                        .iter()
                        .map(|part| {
                            if part == "$" {
                                index.as_ref().unwrap().clone()
                            } else {
                                part.clone()
                            }
                        })
                        .collect::<Vec<_>>();
                    if !paths.insert(&path) {
                        return Err(conflict());
                    }
                    resolved.push((path, &mutation.action));
                }
                resolved.sort_by(|left, right| path_order(&left.0, &right.0));
                for (path, action) in resolved {
                    if !inserting && matches!(action, Action::SetOnInsert(_)) {
                        continue;
                    }
                    if mutate(&mut output, &path, action)? {
                        forced_roots.insert(path[0].clone());
                    }
                }
                let Bson::Document(output) = output else {
                    unreachable!()
                };
                if let Some(old_id) = old_id {
                    let old_bytes = codec::encode(&doc! { "_id": old_id.clone() })?;
                    let new_bytes = codec::encode(
                        &output
                            .get("_id")
                            .map(|id| doc! { "_id": id.clone() })
                            .unwrap_or_default(),
                    )?;
                    if old_bytes != new_bytes || forced_roots.contains("_id") {
                        return Err(immutable());
                    }
                }
                output
            }
        };
        let id = output
            .remove("_id")
            .unwrap_or_else(|| Bson::ObjectId(ObjectId::new()));
        validate_id(&id)?;
        let mut ordered = doc! { "_id": id };
        ordered.extend(output);
        let encoded = codec::encode(&ordered)?;
        let modified = !forced_roots.is_empty() || codec::encode(old)? != encoded;
        if !inserting && modified {
            validate_root(
                &ordered,
                if matches!(self, Self::Fields(_)) {
                    Some(old)
                } else {
                    None
                },
                &forced_roots,
            )?;
        }
        if encoded.len() > MAX_BSON_BYTES {
            return Err(Error::new(
                10334,
                "BSONObjectTooLarge",
                "updated document exceeds 16 MiB",
            ));
        }
        Ok(Applied {
            document: ordered,
            modified,
        })
    }
}

fn update_path(name: &str) -> Result<Vec<String>> {
    let path = name.split('.').map(str::to_owned).collect::<Vec<_>>();
    if path.iter().any(String::is_empty) {
        return Err(Error::new(
            56,
            "EmptyFieldName",
            "update path contains an empty field",
        ));
    }
    if path.len() > 128 {
        return Err(Error::bad_value("update path exceeds nesting limit"));
    }
    let positional = path.iter().filter(|part| part.as_str() == "$").count();
    if path[0] == "$" || positional > 1 {
        return Err(Error::bad_value("invalid positional update path"));
    }
    if path.iter().any(|part| part.starts_with("$[")) {
        return Err(Error::unsupported(
            "filtered and all-element array updates are not implemented",
        ));
    }
    Ok(path)
}

fn path_order(left: &[String], right: &[String]) -> Ordering {
    for (left, right) in left.iter().zip(right) {
        // MongoDB orders unpadded digit-prefixed components by length, then
        // bytes. Other components, including zero-padded names, use byte order.
        let numeric = |part: &str| {
            part.as_bytes()[0].is_ascii_digit() && (part.len() == 1 || !part.starts_with('0'))
        };
        let order = if numeric(left) && numeric(right) {
            left.len().cmp(&right.len()).then_with(|| left.cmp(right))
        } else {
            left.cmp(right)
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    left.len().cmp(&right.len())
}

fn leaf(previous: Option<&Bson>, action: &Action) -> Result<(Option<Bson>, bool)> {
    Ok(match action {
        Action::Set(value) | Action::SetOnInsert(value) => (Some(value.clone()), false),
        Action::Unset => (None, false),
        Action::Arithmetic(operation, operand) => {
            let (value, forced) = operation.apply(operand, previous)?;
            (Some(value), forced)
        }
        Action::Compare(direction, operand) => {
            let value = match previous {
                Some(previous) if compare(previous, operand)? != *direction => previous,
                _ => operand,
            };
            (Some(value.clone()), false)
        }
    })
}

fn mutate(value: &mut Bson, path: &[String], action: &Action) -> Result<bool> {
    let unset = matches!(action, Action::Unset);
    let last = path.len() == 1;
    match value {
        Bson::Document(document) => {
            if last {
                let (replacement, forced) = leaf(document.get(&path[0]), action)?;
                if let Some(value) = replacement {
                    document.insert(&path[0], value);
                } else {
                    document.remove(&path[0]);
                }
                return Ok(forced);
            } else {
                if !document.contains_key(&path[0]) {
                    if unset {
                        return Ok(false);
                    }
                    document.insert(&path[0], Document::new());
                }
                return mutate(document.get_mut(&path[0]).unwrap(), &path[1..], action);
            }
        }
        Bson::Array(values) => {
            let index = path[0]
                .bytes()
                .all(|byte| byte.is_ascii_digit())
                .then(|| path[0].parse::<u32>().ok())
                .flatten();
            let Some(index) = index.map(|index| index as usize) else {
                return if unset { Ok(false) } else { Err(not_viable()) };
            };
            let existed = index < values.len();
            if index >= values.len() {
                if unset {
                    return Ok(false);
                }
                if index - values.len() > 1_500_000 {
                    return Err(Error::new(
                        34,
                        "CannotBackfillArray",
                        "cannot backfill more than 1500000 array elements",
                    ));
                }
                values.resize(index + 1, Bson::Null);
                if !last {
                    values[index] = Bson::Document(Document::new());
                }
            }
            if last {
                let (replacement, forced) = leaf(existed.then(|| &values[index]), action)?;
                values[index] = replacement.unwrap_or(Bson::Null);
                return Ok(forced);
            } else {
                return mutate(&mut values[index], &path[1..], action);
            }
        }
        _ if unset => (),
        _ => return Err(not_viable()),
    }
    Ok(false)
}

fn validate_root(
    document: &Document,
    previous: Option<&Document>,
    forced: &BTreeSet<String>,
) -> Result<()> {
    let fields = document.iter().collect::<Vec<_>>();
    for (index, (name, value)) in fields.iter().enumerate() {
        if !name.starts_with('$') {
            continue;
        }
        if let Some(old_value) = previous.and_then(|document| document.get(*name)) {
            if !forced.contains(*name)
                && codec::encode(&doc! { "v": (*value).clone() })?
                    == codec::encode(&doc! { "v": old_value.clone() })?
            {
                continue;
            }
        }
        let valid = match name.as_str() {
            "$ref" => {
                matches!(value, Bson::String(_))
                    && fields
                        .get(index + 1)
                        .is_some_and(|(name, _)| name.as_str() == "$id")
            }
            "$id" => index > 0 && fields[index - 1].0 == "$ref",
            "$db" => matches!(value, Bson::String(_)) && index > 0 && fields[index - 1].0 == "$id",
            _ => {
                return Err(Error::new(
                    52,
                    "DollarPrefixedFieldName",
                    "root update fields cannot start with '$'",
                ))
            }
        };
        if !valid {
            return Err(Error::new(55, "InvalidDBRef", "invalid root DBRef field"));
        }
    }
    Ok(())
}

fn parse_error(message: impl Into<String>) -> Error {
    Error::new(9, "FailedToParse", message)
}
fn conflict() -> Error {
    Error::new(40, "ConflictingUpdateOperators", "conflicting update paths")
}
fn immutable() -> Error {
    Error::new(
        66,
        "ImmutableField",
        "update would change the immutable _id field",
    )
}
fn not_viable() -> Error {
    Error::new(
        28,
        "PathNotViable",
        "update path cannot traverse this value",
    )
}
