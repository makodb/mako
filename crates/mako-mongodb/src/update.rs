//! Parsed document updates. Mutations build a new document before storage writes.
use crate::{
    arithmetic::{self, Arithmetic},
    codec,
    compare::compare,
    error::{Error, Result},
    key::validate_id,
    query::{ArrayFilter, Query},
    update_array::{ArrayUpdate, Effects},
    update_value::{Bitwise, Clock, CurrentDate},
    MAX_BSON_BYTES,
};
use bson::{doc, Bson, Document};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[path = "update_log.rs"]
mod log;
#[path = "update_tree.rs"]
mod tree;
pub(crate) use log::{Log, Trace};

pub(crate) struct Applied {
    pub document: Document,
    pub modified: bool,
    pub log: Log,
}

pub(crate) enum Update {
    Replacement(Document),
    Pipeline(crate::update_pipeline::Pipeline),
    Fields(Fields),
}

pub(crate) struct Fields {
    mutations: Vec<Mutation>,
    filters: BTreeMap<bson::FieldName, ArrayFilter>,
    tree: Arc<tree::Node>,
    dynamic: bool,
}

pub(crate) struct Mutation {
    path: Vec<bson::FieldName>,
    action: Action,
}

enum Action {
    Set(Bson),
    SetOnInsert(Bson),
    Unset,
    Arithmetic(Arithmetic, Bson),
    Compare(Ordering, Bson),
    Bitwise(Bitwise),
    CurrentDate(CurrentDate),
    Rename(Vec<bson::FieldName>),
    Array(ArrayUpdate),
}

#[derive(Default)]
struct Paths {
    end: bool,
    children: BTreeMap<bson::FieldName, Paths>,
}

impl Paths {
    fn insert(&mut self, path: &[bson::FieldName]) -> bool {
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
    pub(crate) fn needs_position(&self) -> bool {
        matches!(self, Self::Fields(fields) if fields.mutations.iter().any(|mutation| mutation.path.iter().any(|part| part == "$")))
    }

    #[cfg(test)]
    pub fn parse(value: &Bson, multi: bool, filter_values: &[Bson]) -> Result<Self> {
        Self::parse_with_context(
            value,
            multi,
            filter_values,
            &crate::expression::Context::default(),
        )
    }

    pub fn parse_with_context(
        value: &Bson,
        multi: bool,
        filter_values: &[Bson],
        context: &crate::expression::Context,
    ) -> Result<Self> {
        if let Bson::Array(values) = value {
            crate::update_pipeline::Pipeline::validate_envelope(values)?;
        }
        let filters = ArrayFilter::parse_all(filter_values)?;
        let document = match value {
            Bson::Document(document) => document,
            Bson::Array(values) => {
                if !filters.is_empty() {
                    return Err(parse_error(
                        "array filters are not allowed with update pipelines",
                    ));
                }
                return Ok(Self::Pipeline(crate::update_pipeline::Pipeline::parse(
                    values, context,
                )?));
            }
            _ => return Err(parse_error("update must be a document or pipeline")),
        };
        if !document
            .keys()
            .next()
            .is_some_and(|key| key.starts_with('$'))
        {
            if multi {
                return Err(parse_error(
                    "multi update is not supported for replacement-style update",
                ));
            }
            return Ok(Self::Replacement(document.clone()));
        }
        let mut tree = tree::Node::object();
        let mut mutations = Vec::new();
        let mut used_filters = BTreeSet::new();
        let mut dynamic = false;
        for (operator, operand) in document {
            match operator.as_str() {
                Some("$set") | Some("$unset") | Some("$setOnInsert") | Some("$inc") | Some("$mul") | Some("$min") | Some("$max")
                | Some("$rename") | Some("$currentDate") | Some("$bit") | Some("$push") | Some("$pop") | Some("$pull") | Some("$pullAll")
                | Some("$addToSet") => (),
                _ => return Err(parse_error(format!("Unknown modifier: {operator}. Expected a valid update modifier or pipeline-style update specified as an array"))),
            }
            let Some(fields) = operand.as_document() else {
                let prefix = format!("Modifiers operate on fields but we found type {} instead. For example: {{$mod: {{<field>: ...}}}} not ",crate::command::bson_type_name(operand));
                return Err(modifier_error(
                    9,
                    "FailedToParse",
                    &prefix,
                    operator,
                    operand,
                )?);
            };
            for (name, value) in fields {
                if operator == "$rename" {
                    let source = rename_source_path(name)?;
                    let target = value
                        .as_string_bytes()
                        .ok_or_else(|| Error::bad_value("rename target must be a string"))?;
                    if target.contains(&0) {
                        return Err(Error::new(
                            9867600,
                            "Location9867600",
                            "rename target contains a NUL byte",
                        ));
                    }
                    let path = path_components(target)?;
                    if source
                        .iter()
                        .chain(&path)
                        .any(|part| part == "$" || array_identifier(part))
                    {
                        return Err(Error::bad_value("rename cannot use dynamic array paths"));
                    }
                    if source.starts_with(&path) || path.starts_with(&source) {
                        return Err(Error::bad_value(
                            "rename paths must be distinct and nonoverlapping",
                        ));
                    }
                    tree.insert(&source, None)?;
                    tree.insert(&path, Some(mutations.len()))?;
                    mutations.push(Mutation {
                        path,
                        action: Action::Rename(source),
                    });
                    continue;
                }
                let path = update_path(name)?;
                for (index, part) in path.iter().enumerate() {
                    if array_identifier(part) {
                        if index == 0 {
                            return Err(Error::bad_value(
                                "array identifier cannot start an update path",
                            ));
                        }
                        dynamic = true;
                        let identifier = &part.as_bytes()[2..part.len() - 1];
                        if !identifier.is_empty() {
                            if !filters.contains_key(identifier) {
                                return Err(Error::from_bytes(
                                    2,
                                    "BadValue",
                                    [
                                        b"No array filter found for identifier '".as_slice(),
                                        identifier,
                                        b"' in path '",
                                        name.as_bytes(),
                                        b"'",
                                    ]
                                    .concat(),
                                ));
                            }
                            used_filters.insert(bson::FieldName::from(identifier));
                        }
                    }
                }
                tree.insert(&path, Some(mutations.len()))?;
                let action = match operator.as_str() {
                    Some("$set") => Action::Set(value.clone()),
                    Some("$setOnInsert") => Action::SetOnInsert(value.clone()),
                    Some("$inc") | Some("$mul") => {
                        if arithmetic::validate(value).is_err() {
                            let prefix = if operator == "$inc" {
                                "Cannot increment with non-numeric argument: "
                            } else {
                                "Cannot multiply with non-numeric argument: "
                            };
                            return Err(modifier_error(14, "TypeMismatch", prefix, name, value)?);
                        }
                        Action::Arithmetic(
                            if operator == "$inc" {
                                Arithmetic::Add
                            } else {
                                Arithmetic::Multiply
                            },
                            value.clone(),
                        )
                    }
                    Some("$min") => Action::Compare(Ordering::Greater, value.clone()),
                    Some("$max") => Action::Compare(Ordering::Less, value.clone()),
                    Some("$bit") => Action::Bitwise(Bitwise::parse(value)?),
                    Some("$currentDate") => Action::CurrentDate(CurrentDate::parse(value)?),
                    Some("$push") | Some("$pop") | Some("$pull") | Some("$pullAll")
                    | Some("$addToSet") => Action::Array(ArrayUpdate::parse(
                        operator.as_str().expect("recognized array update operator"),
                        value,
                    )?),
                    _ => Action::Unset,
                };
                mutations.push(Mutation { path, action });
            }
        }
        if let Some(name) = filters.keys().find(|name| !used_filters.contains(*name)) {
            let mut message =
                format!("The array filter for identifier '{name}' was not used in the update ")
                    .into_bytes();
            crate::bson_diagnostic::document(&mut message, document)?;
            return Err(Error::from_bytes(9, "FailedToParse", message));
        }
        Ok(Self::Fields(Fields {
            mutations,
            filters,
            tree: Arc::new(tree),
            dynamic,
        }))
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
            if path.iter().any(bson::FieldName::is_empty) {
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

    pub fn apply(
        &self,
        old: &Document,
        query: &Query,
        inserting: bool,
        upsert: bool,
        clock: &Clock,
    ) -> Result<Applied> {
        let old_id = old.get("_id");
        let original = codec::encode(old)?;
        let mut force_write = false;
        let mut in_place = false;
        let mut trace = None;
        let mut output = match self {
            Self::Replacement(_) | Self::Pipeline(_) => {
                let mut output = match self {
                    Self::Replacement(replacement) => replacement.clone(),
                    Self::Pipeline(pipeline) => pipeline.apply(old)?,
                    _ => unreachable!(),
                };
                if matches!(self, Self::Replacement(_)) {
                    // Rebuilding an otherwise identical replacement still counts
                    // as a write when _id was omitted or fields were reordered.
                    // Keeping the sole _id with an empty replacement is a no-op.
                    force_write = codec::encode(&output)? != original
                        && (!output.is_empty() || old.len() > 1);
                }
                if !output.contains_key("_id") {
                    if let Some(id) = old_id {
                        output.insert("_id", id.clone());
                    }
                }
                if matches!(self, Self::Pipeline(_)) {
                    force_write = codec::encode(&output)? != original;
                }
                if let Some(id) = output.get("_id") {
                    if inserting && matches!(id, Bson::Array(_)) {
                        return Err(Error::new(
                            54,
                            "NotSingleValueField",
                            "upsert identifier cannot be an array",
                        ));
                    }
                    if !inserting {
                        validate_id(id)?;
                    }
                    if let Some(old_id) = old_id {
                        // Equivalence under a query locale does not allow a
                        // replacement to alter the immutable identifier.
                        let _binary = crate::collation::Collation::default().enter();
                        if compare(id, old_id)? != Ordering::Equal {
                            let mut message = b"After applying the update, the (immutable) field '_id' was found to have been altered to _id: ".to_vec();
                            crate::bson_diagnostic::value(&mut message, id)?;
                            return Err(Error::from_bytes(66, "ImmutableField", message));
                        }
                    }
                    if inserting {
                        validate_id(id)?;
                    }
                }
                output
            }
            Self::Fields(fields) => {
                let mutations = &fields.mutations;
                let positional = mutations
                    .iter()
                    .any(|mutation| mutation.path.iter().any(|part| part == "$"));
                let position = if positional {
                    query.position(old)?.map(|index| index.to_string())
                } else {
                    None
                };
                if positional && position.is_none() && !fields.dynamic {
                    return Err(missing_position());
                }
                let mut execution = Execution {
                    output: Bson::Document(old.clone()),
                    old,
                    mutations,
                    filters: &fields.filters,
                    position: position.map(Into::into),
                    trace: (!inserting && crate::replica::active()).then(Box::<Trace>::default),
                    inserting,
                    clock,
                    force_write: false,
                    // In-place eligibility only affects the size limit when the
                    // original document already exceeds it after generated _id.
                    in_place: original.len() > MAX_BSON_BYTES,
                };
                if fields.dynamic {
                    fields.tree.apply(&mut Vec::new(), &mut execution)?;
                } else {
                    let mut resolved = Vec::new();
                    let mut paths = Paths::default();
                    for mutation in mutations {
                        if let Action::Rename(source) = &mutation.action {
                            if !paths.insert(source) {
                                return Err(conflict());
                            }
                        }
                        let path = mutation
                            .path
                            .iter()
                            .map(|part| {
                                if part == "$" {
                                    execution.position.as_ref().unwrap().clone()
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
                        execution.execute(&path, action)?;
                    }
                }
                force_write = execution.force_write;
                trace = execution.trace;
                in_place = execution.in_place;
                let Bson::Document(output) = execution.output else {
                    unreachable!()
                };
                output
            }
        };
        let id = output
            .remove("_id")
            .unwrap_or_else(|| Bson::ObjectId(crate::object_id::on_member()));
        validate_id(&id)?;
        let mut ordered = doc! { "_id": id };
        ordered.extend(output);
        let encoded = codec::encode(&ordered)?;
        let modified = force_write || original != encoded;
        if !inserting && modified && matches!(self, Self::Replacement(_)) {
            validate_root(&ordered, None, false, None)?;
        }
        if encoded.len() > MAX_BSON_BYTES && (inserting || (modified && !in_place)) {
            let positional = matches!(self, Self::Fields(fields) if fields.mutations.iter().any(|mutation| mutation.path.iter().any(|part| part == "$")));
            let express =
                !upsert && !positional && query.literal_id && query.fast_point_id().is_some();
            return Err(Error::new(
                if inserting {
                    17420
                } else if express {
                    10334
                } else {
                    17419
                },
                if inserting {
                    "Location17420"
                } else if express {
                    "BSONObjectTooLarge"
                } else {
                    "Location17419"
                },
                "updated document exceeds 16 MiB",
            ));
        }
        if inserting || modified {
            crate::insert::validate_storage_depth(&ordered)?;
        }
        Ok(Applied {
            document: ordered,
            modified,
            log: match self {
                Self::Replacement(_) => Log::Replacement,
                _ => trace.map_or(Log::Pipeline, Log::Modifiers),
            },
        })
    }
}

struct Execution<'a> {
    trace: Option<Box<Trace>>,
    output: Bson,
    old: &'a Document,
    mutations: &'a [Mutation],
    filters: &'a BTreeMap<bson::FieldName, ArrayFilter>,
    position: Option<bson::FieldName>,
    inserting: bool,
    clock: &'a Clock,
    force_write: bool,
    in_place: bool,
}

impl Execution<'_> {
    fn execute(&mut self, path: &[bson::FieldName], action: &Action) -> Result<()> {
        if !self.inserting && matches!(action, Action::SetOnInsert(_)) {
            return Ok(());
        }
        if let Some(trace) = &mut self.trace {
            trace.record(self.old, path, action);
        }
        if let Action::Rename(source) = action {
            let Some(value) = rename_source(&self.output, source)?.cloned() else {
                return Ok(());
            };
            self.in_place = false;
            rename_target(&self.output, path)?;
            mutate(&mut self.output, path, &Action::Set(value))?;
            self.force_write = true;
            validate_field(&self.output, self.old, path, self.inserting, true, true)?;
            mutate(&mut self.output, source, &Action::Unset)?;
            validate_field(&self.output, self.old, source, self.inserting, false, true)?;
            return Ok(());
        }
        let before = if self.in_place {
            encoded_at(&self.output, path)?
        } else {
            None
        };
        let effects = if let Action::CurrentDate(kind) = action {
            // Consume ticks before path creation and its potential errors.
            mutate(
                &mut self.output,
                path,
                &Action::Set(kind.value(self.clock)?),
            )?;
            Effects::forced(true)
        } else {
            mutate_at(&mut self.output, path, action, self.old.get("_id"))?
        };
        if self.in_place {
            let after = encoded_at(&self.output, path)?;
            self.in_place = match (&before, &after) {
                (None, None) => true,
                (Some(before), Some(after)) => {
                    if matches!(action, Action::Array(_)) {
                        before == after && !effects.force_write
                    } else {
                        before.len() == after.len()
                    }
                }
                _ => false,
            };
        }
        self.force_write |= effects.force_write;
        let storage_validation = !matches!(action, Action::Array(array) if array.removes());
        validate_field(
            &self.output,
            self.old,
            path,
            self.inserting,
            effects.force_validation,
            storage_validation,
        )
    }
}

fn encoded_at(root: &Bson, path: &[bson::FieldName]) -> Result<Option<Vec<u8>>> {
    let mut value = root;
    for part in path {
        let child = match value {
            Bson::Document(document) => document.get(part),
            Bson::Array(values) => part
                .parse::<usize>()
                .ok()
                .and_then(|index| values.get(index)),
            _ => None,
        };
        let Some(child) = child else {
            return Ok(None);
        };
        value = child;
    }
    codec::encode(&doc! { "v": value }).map(Some)
}

fn path_components(name: impl AsRef<[u8]>) -> Result<Vec<bson::FieldName>> {
    let name = name.as_ref();
    if name.is_empty() {
        return Err(Error::new(
            56,
            "EmptyFieldName",
            "An empty update path is not valid.",
        ));
    }
    let path = name
        .split(|byte| *byte == b'.')
        .map(bson::FieldName::from)
        .collect::<Vec<_>>();
    if path.iter().any(bson::FieldName::is_empty) {
        return Err(Error::new(
            56,
            "EmptyFieldName",
            "update path contains an empty field",
        ));
    }
    if path.len() > 128 {
        return Err(Error::bad_value("update path exceeds nesting limit"));
    }
    Ok(path)
}

fn update_path(name: impl AsRef<[u8]>) -> Result<Vec<bson::FieldName>> {
    let path = path_components(name)?;
    let positional = path
        .iter()
        .filter(|part| part.as_str() == Some("$"))
        .count();
    if path[0] == "$" || positional > 1 {
        return Err(Error::bad_value("invalid positional update path"));
    }
    Ok(path)
}

fn array_identifier(part: impl AsRef<[u8]>) -> bool {
    let part = part.as_ref();
    part.starts_with(b"$[") && part.ends_with(b"]")
}

fn rename_source_path(name: impl AsRef<[u8]>) -> Result<Vec<bson::FieldName>> {
    let path = path_components(name)?;
    // These source-path failures precede parsing the rename operand. Positional
    // and all-element components elsewhere are rejected after target validation.
    if path[0] == "$"
        || array_identifier(&path[0])
        || path
            .iter()
            .filter(|part| part.as_str() == Some("$"))
            .count()
            > 1
        || path
            .iter()
            .any(|part| array_identifier(part) && part != "$[]")
    {
        return Err(Error::bad_value("invalid rename source path"));
    }
    Ok(path)
}

fn rename_source<'a>(mut value: &'a Bson, path: &[bson::FieldName]) -> Result<Option<&'a Bson>> {
    let mut array = false;
    for part in path {
        let child = match value {
            Bson::Document(document) => document.get(part),
            Bson::Array(values) => {
                array = true;
                let index = part
                    .bytes()
                    .all(|byte| byte.is_ascii_digit())
                    .then(|| part.parse::<u32>().ok())
                    .flatten()
                    .ok_or_else(not_viable)?;
                values.get(index as usize)
            }
            _ => return Err(not_viable()),
        };
        let Some(child) = child else {
            return Ok(None);
        };
        value = child;
    }
    if array {
        return Err(Error::bad_value("rename source cannot traverse an array"));
    }
    Ok(Some(value))
}

fn rename_target(mut value: &Bson, path: &[bson::FieldName]) -> Result<()> {
    for part in path {
        match value {
            Bson::Document(document) => {
                let Some(child) = document.get(part) else {
                    return Ok(());
                };
                value = child;
            }
            Bson::Array(_) => {
                return Err(Error::bad_value("rename target cannot traverse an array"))
            }
            _ => return Err(not_viable()),
        }
    }
    Ok(())
}

pub(crate) fn path_order(left: &[bson::FieldName], right: &[bson::FieldName]) -> Ordering {
    for (left, right) in left.iter().zip(right) {
        // MongoDB orders unpadded digit-prefixed components by length, then
        // bytes. Other components, including zero-padded names, use byte order.
        let numeric = |part: &bson::FieldName| {
            !part.is_empty()
                && part.as_bytes()[0].is_ascii_digit()
                && (part.len() == 1 || !part.starts_with('0'))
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

fn leaf(
    previous: Option<&Bson>,
    action: &Action,
    field: &bson::FieldName,
    id: Option<&Bson>,
) -> Result<(Option<Bson>, Effects)> {
    Ok(match action {
        Action::Set(value) | Action::SetOnInsert(value) => {
            (Some(value.clone()), Effects::default())
        }
        Action::Unset => (None, Effects::default()),
        Action::Arithmetic(operation, operand) => {
            if let Some(value) = previous.filter(|value| arithmetic::validate(value).is_err()) {
                let operator = if *operation == Arithmetic::Add {
                    "$inc"
                } else {
                    "$mul"
                };
                let mut message =
                    format!("Cannot apply {operator} to a value of non-numeric type. ")
                        .into_bytes();
                if let Some(id) = id {
                    message.extend_from_slice(b"{_id: ");
                    crate::bson_diagnostic::value(&mut message, id)?;
                    message.push(b'}');
                } else {
                    message.extend_from_slice(b"{no id}");
                }
                message.extend_from_slice(b" has the field '");
                message.extend_from_slice(field.as_bytes());
                message.extend_from_slice(
                    format!(
                        "' of non-numeric type {}",
                        crate::command::bson_type_name(value)
                    )
                    .as_bytes(),
                );
                return Err(Error::from_bytes(14, "TypeMismatch", message));
            }
            let (value, forced) = operation.apply(operand, previous)?;
            (Some(value), Effects::forced(forced))
        }
        Action::Compare(direction, operand) => {
            let value = match previous {
                Some(previous) if compare(previous, operand)? != *direction => previous,
                _ => operand,
            };
            (Some(value.clone()), Effects::default())
        }
        Action::Bitwise(operation) => (Some(operation.apply(previous)?), Effects::default()),
        Action::Array(operation) => operation.apply(previous)?,
        Action::CurrentDate(_) | Action::Rename(_) => unreachable!("document-level action"),
    })
}

fn mutate(value: &mut Bson, path: &[bson::FieldName], action: &Action) -> Result<Effects> {
    mutate_at(value, path, action, None)
}

fn mutate_at(
    value: &mut Bson,
    path: &[bson::FieldName],
    action: &Action,
    id: Option<&Bson>,
) -> Result<Effects> {
    let unset = matches!(action, Action::Unset);
    let creates = !unset && !matches!(action, Action::Array(array) if array.removes());
    let last = path.len() == 1;
    match value {
        Bson::Document(document) => {
            if last {
                let (replacement, forced) = leaf(document.get(&path[0]), action, &path[0], id)?;
                if let Some(value) = replacement {
                    document.insert(&path[0], value);
                } else {
                    document.remove(&path[0]);
                }
                return Ok(forced);
            } else {
                if !document.contains_key(&path[0]) {
                    if !creates {
                        return Ok(Effects::default());
                    }
                    document.insert(&path[0], Document::new());
                }
                return mutate_at(document.get_mut(&path[0]).unwrap(), &path[1..], action, id);
            }
        }
        Bson::Array(values) => {
            let index = path[0]
                .bytes()
                .all(|byte| byte.is_ascii_digit())
                .then(|| path[0].parse::<u32>().ok())
                .flatten();
            let Some(index) = index.map(|index| index as usize) else {
                return if unset {
                    Ok(Effects::default())
                } else {
                    Err(not_viable())
                };
            };
            let existed = index < values.len();
            if index >= values.len() {
                if !creates {
                    return Ok(Effects::default());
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
                let (replacement, forced) =
                    leaf(existed.then(|| &values[index]), action, &path[0], id)?;
                values[index] = replacement.unwrap_or(Bson::Null);
                return Ok(forced);
            } else {
                return mutate_at(&mut values[index], &path[1..], action, id);
            }
        }
        _ if unset => (),
        _ => return Err(not_viable()),
    }
    Ok(Effects::default())
}

fn validate_field(
    value: &Bson,
    old: &Document,
    path: &[bson::FieldName],
    inserting: bool,
    forced: bool,
    storage_validation: bool,
) -> Result<()> {
    let name = &path[0];
    let document = value.as_document().expect("update root remains a document");
    if name == "_id" {
        if let Some(old_id) = old.get("_id") {
            let previous = codec::encode(&doc! { "_id": old_id.clone() })?;
            let current = codec::encode(
                &document
                    .get("_id")
                    .map(|id| doc! { "_id": id.clone() })
                    .unwrap_or_default(),
            )?;
            if previous != current || forced {
                return Err(immutable());
            }
        }
    }
    if storage_validation
        && !inserting
        && name.starts_with('$')
        && (path.len() == 1 || !old.contains_key(name))
    {
        validate_root(document, Some(old), forced, Some(name))?;
    }
    Ok(())
}

fn validate_root(
    document: &Document,
    previous: Option<&Document>,
    forced: bool,
    only: Option<&bson::FieldName>,
) -> Result<()> {
    let fields = document.iter().collect::<Vec<_>>();
    for (index, (name, value)) in fields.iter().enumerate() {
        if !name.starts_with('$') || only.is_some_and(|only| only != *name) {
            continue;
        }
        if let Some(old_value) = previous.and_then(|document| document.get(*name)) {
            if !forced
                && codec::encode(&doc! { "v": (*value).clone() })?
                    == codec::encode(&doc! { "v": old_value.clone() })?
            {
                continue;
            }
        }
        let valid = match name.as_str() {
            Some("$ref") => {
                value.as_string_bytes().is_some()
                    && fields
                        .get(index + 1)
                        .is_some_and(|(name, _)| name.as_str() == Some("$id"))
            }
            Some("$id") => index > 0 && fields[index - 1].0 == "$ref",
            Some("$db") => {
                value.as_string_bytes().is_some() && index > 0 && fields[index - 1].0 == "$id"
            }
            _ => {
                return Err(Error::from_bytes(52, "DollarPrefixedFieldName", [b"The dollar ($) prefixed field '".as_slice(), name.as_bytes(), b"' in '", name.as_bytes(), b"' is not allowed in the context of an update's replacement document. Consider using an aggregation pipeline with $replaceWith."].concat()))
            }
        };
        if !valid {
            return Err(Error::new(55, "InvalidDBRef", "invalid root DBRef field"));
        }
    }
    Ok(())
}

fn modifier_error(
    code: i32,
    kind: &'static str,
    prefix: &str,
    field: &bson::FieldName,
    value: &Bson,
) -> Result<Error> {
    let mut message = prefix.as_bytes().to_vec();
    message.push(b'{');
    message.extend_from_slice(field.as_bytes());
    message.extend_from_slice(b": ");
    crate::bson_diagnostic::value(&mut message, value)?;
    message.push(b'}');
    Ok(Error::from_bytes(code, kind, message))
}

fn parse_error(message: impl Into<String>) -> Error {
    Error::new(9, "FailedToParse", message)
}
fn missing_position() -> Error {
    Error::bad_value("The positional operator did not find the match needed from the query.")
}

fn conflict() -> Error {
    Error::new(40, "ConflictingUpdateOperators", "conflicting update paths")
}
fn immutable() -> Error {
    Error::new(
        66,
        "ImmutableField",
        "Performing an update on the path '_id' would modify the immutable field '_id'",
    )
}
fn not_viable() -> Error {
    Error::new(
        28,
        "PathNotViable",
        "update path cannot traverse this value",
    )
}
