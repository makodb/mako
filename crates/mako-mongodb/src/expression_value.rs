//! Shared expression values. Pipeline intermediates can exceed BSON's output
//! limit without allocating another copy of every referenced payload.
use crate::error::{Error, Result};
use bson::{Bson, Document};
use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
};

#[path = "expression_memory.rs"]
mod memory;
#[path = "expression_value_memory.rs"]
mod sizing;
use memory::Budget;
pub(crate) use memory::Layout;

#[path = "expression_value_query.rs"]
mod query;
#[path = "expression_value_serialization.rs"]
mod serialization;

#[path = "expression_value_storage.rs"]
pub(crate) mod storage;

#[derive(Clone)]
pub(crate) struct Value(Arc<Inner>);

#[derive(Clone)]
struct Inner {
    data: Data,
    bytes: usize,
    memory: usize,
    depth: usize,
    budget: Budget,
    source_bson: bool,
    array_set: bool,
    has_missing: bool,
    classic_snapshot: OnceLock<usize>,
}

impl Inner {
    fn detach_children(&mut self, pending: &mut Vec<Value>) {
        match std::mem::replace(&mut self.data, Data::Scalar(Bson::Null)) {
            Data::Array(values) => pending.extend(values),
            Data::Object { fields, .. } => {
                pending.extend(fields.into_iter().map(|(_, value)| value));
            }
            Data::Missing | Data::Scalar(_) => (),
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // Pipeline intermediates may be much deeper than stored BSON. Free
        // uniquely owned descendants iteratively, including shared DAG edges.
        let mut pending = Vec::new();
        self.detach_children(&mut pending);
        while let Some(value) = pending.pop() {
            if let Some(mut inner) = Arc::into_inner(value.0) {
                inner.detach_children(&mut pending);
            }
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct RowMetadata {
    index_key: Option<Value>,
    sort_key: Option<Value>,
    record_id: Option<Bson>,
    random: Option<f64>,
    text_score: Option<f64>,
    fusion: Option<(f64, Option<Value>)>,
    near: Option<(f64, Value)>,
}

#[derive(Clone)]
pub(crate) enum Data {
    Missing,
    Scalar(Bson),
    Array(Vec<Value>),
    Object {
        fields: Vec<(bson::FieldName, Value)>,
        index: BTreeMap<bson::FieldName, usize>,
        // Aggregation metadata belongs to a row, never its BSON fields.
        metadata: Option<Arc<RowMetadata>>,
    },
}

impl Value {
    /// Native group output enters the classic pipeline as allocated Values.
    /// Validate the entire result before a residual stage can discard fields.
    pub fn validate_classic_strings(&self) -> Result<()> {
        if self.bytes() < crate::MAX_BSON_BYTES {
            return Ok(());
        }
        let mut pending = vec![self];
        let mut visited = std::collections::HashSet::new();
        while let Some(value) = pending.pop() {
            if value.bytes() < crate::MAX_BSON_BYTES || !visited.insert(value.identity()) {
                continue;
            }
            match value.data() {
                Data::Scalar(scalar)
                    if scalar
                        .as_string_bytes()
                        .is_some_and(|text| text.len() >= crate::MAX_BSON_BYTES) =>
                {
                    return Err(Error::new(
                        16493,
                        "Location16493",
                        format!(
                            "RCString too large. Requires size={} < limit={}",
                            scalar.as_string_bytes().unwrap().len(),
                            crate::MAX_BSON_BYTES,
                        ),
                    ));
                }
                Data::Array(values) => pending.extend(values),
                Data::Object { fields, .. } => {
                    pending.extend(fields.iter().map(|(_, value)| value))
                }
                _ => (),
            }
        }
        Ok(())
    }

    pub fn from_bson(value: Bson) -> Result<Self> {
        match value {
            Bson::Document(document) => Self::document(document, true),
            Bson::Array(values) => Ok(Self::array_with_source(
                values
                    .into_iter()
                    .map(Self::from_bson)
                    .collect::<Result<_>>()?,
                true,
            )),
            value => {
                let bytes = crate::expression::value_size(&value)?;
                let depth = bson_depth(&value);
                let memory = scalar_memory(&value, bytes);
                let budget = match &value {
                    // Value + scoped-code storage is 80 bytes; BSON's length
                    // headers and terminator contribute nine bytes instead.
                    value if crate::legacy_value::scope(value).is_some() => {
                        bytes.saturating_add(71)
                    }
                    _ => memory,
                };
                Ok(Self(Arc::new(Inner {
                    data: Data::Scalar(value),
                    bytes,
                    memory,
                    depth,
                    budget: Budget::Fixed(budget),
                    source_bson: false,
                    array_set: false,
                    has_missing: false,
                    classic_snapshot: OnceLock::new(),
                })))
            }
        }
    }

    pub fn from_document(document: Document) -> Result<Self> {
        Self::document(document, false)
    }

    pub(crate) fn from_reply_fields(fields: Vec<(bson::FieldName, Bson)>) -> Result<Self> {
        Self::document(fields, false)
    }

    fn document(
        document: impl IntoIterator<Item = (bson::FieldName, Bson)>,
        owned: bool,
    ) -> Result<Self> {
        Ok(Self::build_object(
            document
                .into_iter()
                .map(|(name, value)| Ok((name, Self::from_bson(value)?)))
                .collect::<Result<_>>()?,
            Budget::bson(owned),
        ))
    }

    pub fn object(fields: Vec<(bson::FieldName, Value)>) -> Self {
        let mut layout = Layout::default();
        for (name, _) in &fields {
            layout.insert(name);
        }
        Self::object_with_layout(fields, layout)
    }

    pub fn object_with_layout(fields: Vec<(bson::FieldName, Value)>, layout: Layout) -> Self {
        Self::build_object(fields, Budget::Object(layout))
    }

    pub fn with_literal_field(&self, name: impl AsRef<[u8]>, value: Option<Self>) -> Self {
        let name = name.as_ref();
        let (budget, order) = self.0.budget.edit(self, name);
        let mut fields: BTreeMap<_, _> = self.fields().unwrap().iter().cloned().collect();
        match value.filter(|value| !value.is_missing()) {
            Some(value) => {
                fields.insert(bson::FieldName::from(name), value);
            }
            None => {
                fields.remove(name);
            }
        }
        let fields = order
            .into_iter()
            .filter_map(|name| fields.remove(&name).map(|value| (name, value)))
            .collect();
        // Freezing a modified document clears its previous size snapshot.
        Self::build_object(fields, budget).with_metadata(self)
    }

    fn build_object(mut fields: Vec<(bson::FieldName, Value)>, budget: Budget) -> Self {
        fields.retain(|(_, value)| !value.is_missing());
        let mut bytes = 5usize;
        let mut depth = 1;
        // Object memory uses an estimate; matching every backing BSON/cache
        // layout in the reference remains a resource-audit item.
        let mut memory = 128usize;
        let mut index = BTreeMap::new();
        let source_bson = matches!(budget, Budget::Bson { .. });
        for (position, (name, value)) in fields.iter().enumerate() {
            bytes = bytes
                .saturating_add(name.len())
                .saturating_add(2)
                .saturating_add(value.bytes());
            depth = depth.max(value.depth().saturating_add(1));
            memory = memory
                .saturating_add(name.len() + 32)
                .saturating_add(value.memory());
            if source_bson {
                // Diagnostic BSON can contain repeated names. Field paths
                // see the first value, while iteration preserves them all.
                index.entry(name.clone()).or_insert(position);
            } else {
                index.insert(name.clone(), position);
            }
        }
        Self(Arc::new(Inner {
            has_missing: fields.iter().any(|(_, value)| value.has_missing_slots()),
            data: Data::Object {
                fields,
                index,
                metadata: None,
            },
            bytes,
            memory,
            depth,
            budget,
            source_bson,
            array_set: false,
            classic_snapshot: OnceLock::new(),
        }))
    }

    pub fn array(values: Vec<Self>) -> Self {
        Self::array_with_source(values, false)
    }

    pub fn is_array_set(&self) -> bool {
        self.0.array_set
    }

    pub fn array_set(values: Vec<Self>) -> Self {
        let mut value = Self::array(values);
        Arc::get_mut(&mut value.0).unwrap().array_set = true;
        value
    }

    fn array_with_source(values: Vec<Self>, source_bson: bool) -> Self {
        let mut bytes = 5usize;
        let mut depth = 1;
        // The pinned 64-bit reference counts 56 bytes for an array value and
        // its shared vector, plus the logical sizes of its children.
        let mut memory = 56usize;
        let mut index = 0usize;
        for value in &values {
            if !value.is_missing() {
                bytes = bytes
                    .saturating_add(index.to_string().len())
                    .saturating_add(2)
                    .saturating_add(value.bytes());
                index += 1;
            }
            depth = depth.max(value.depth().saturating_add(1));
            memory = memory.saturating_add(value.memory());
        }
        Self(Arc::new(Inner {
            has_missing: values.iter().any(Value::has_missing_slots),
            data: Data::Array(values),
            bytes,
            memory,
            depth,
            budget: Budget::Array,
            source_bson,
            array_set: false,
            classic_snapshot: OnceLock::new(),
        }))
    }

    /// Missing can occupy an internal array slot. BSON output omits that slot;
    /// logical indexing, comparison and allocation still include it.
    pub fn missing() -> Self {
        let mut value = Self::null();
        Arc::get_mut(&mut value.0).unwrap().data = Data::Missing;
        Arc::get_mut(&mut value.0).unwrap().has_missing = true;
        value
    }

    pub fn has_missing_slots(&self) -> bool {
        self.0.has_missing
    }

    pub fn is_missing(&self) -> bool {
        matches!(self.data(), Data::Missing)
    }

    pub fn null() -> Self {
        Self(Arc::new(Inner {
            has_missing: false,
            data: Data::Scalar(Bson::Null),
            bytes: 0,
            memory: 16,
            depth: 0,
            budget: Budget::Fixed(16),
            source_bson: false,
            array_set: false,
            classic_snapshot: OnceLock::new(),
        }))
    }

    pub fn int32(value: i32) -> Self {
        Self(Arc::new(Inner {
            has_missing: false,
            data: Data::Scalar(Bson::Int32(value)),
            bytes: 4,
            memory: 16,
            depth: 0,
            budget: Budget::Fixed(16),
            source_bson: false,
            array_set: false,
            classic_snapshot: OnceLock::new(),
        }))
    }

    pub fn data(&self) -> &Data {
        &self.0.data
    }

    fn metadata(&self) -> Option<&Arc<RowMetadata>> {
        match self.data() {
            Data::Object { metadata, .. } => metadata.as_ref(),
            _ => None,
        }
    }

    pub(crate) fn index_key(&self) -> Option<&Value> {
        self.metadata()?.index_key.as_ref()
    }

    pub(crate) fn with_index_key(mut self, key: Value) -> Self {
        if let Data::Object { metadata, .. } = &mut Arc::make_mut(&mut self.0).data {
            Arc::make_mut(metadata.get_or_insert_with(Default::default)).index_key = Some(key);
        }
        self
    }

    pub(crate) fn sort_key(&self) -> Option<&Value> {
        self.metadata()?.sort_key.as_ref()
    }

    pub(crate) fn with_sort_key(mut self, key: Value) -> Self {
        if let Data::Object { metadata, .. } = &mut Arc::make_mut(&mut self.0).data {
            Arc::make_mut(metadata.get_or_insert_with(Default::default)).sort_key = Some(key);
        }
        self
    }

    pub(crate) fn record_id(&self) -> Option<&Bson> {
        self.metadata()?.record_id.as_ref()
    }

    pub(crate) fn without_record_id(mut self) -> Self {
        if self.record_id().is_some() {
            if let Data::Object {
                metadata: Some(metadata),
                ..
            } = &mut Arc::make_mut(&mut self.0).data
            {
                Arc::make_mut(metadata).record_id = None;
            }
        }
        self
    }

    pub(crate) fn with_record_id(mut self, id: Bson) -> Self {
        if let Data::Object { metadata, .. } = &mut Arc::make_mut(&mut self.0).data {
            Arc::make_mut(metadata.get_or_insert_with(Default::default)).record_id = Some(id);
        }
        self
    }

    pub(crate) fn text_score(&self) -> Option<f64> {
        self.metadata()?.text_score
    }

    pub(crate) fn fusion(&self) -> Option<&(f64, Option<Value>)> {
        self.metadata()?.fusion.as_ref()
    }

    pub(crate) fn with_fusion(mut self, score: f64, details: Option<Value>) -> Self {
        if let Data::Object { metadata, .. } = &mut Arc::make_mut(&mut self.0).data {
            Arc::make_mut(metadata.get_or_insert_with(Default::default)).fusion =
                Some((score, details));
        }
        self
    }

    pub(crate) fn with_text_score(mut self, value: Option<f64>) -> Self {
        if self.text_score() != value {
            if let Data::Object { metadata, .. } = &mut Arc::make_mut(&mut self.0).data {
                Arc::make_mut(metadata.get_or_insert_with(Default::default)).text_score = value;
            }
        }
        self
    }

    pub(crate) fn rand_val(&self) -> Option<f64> {
        self.metadata()?.random
    }

    pub(crate) fn proximity(&self) -> Option<&(f64, Value)> {
        self.metadata()?.near.as_ref()
    }

    pub(crate) fn with_rand_val(mut self, value: Option<f64>) -> Self {
        if self.rand_val() != value {
            if let Data::Object { metadata, .. } = &mut Arc::make_mut(&mut self.0).data {
                Arc::make_mut(metadata.get_or_insert_with(Default::default)).random = value;
            }
        }
        self
    }

    pub(crate) fn with_proximity(mut self, distance: f64, point: Self) -> Self {
        if let Data::Object { metadata, .. } = &mut Arc::make_mut(&mut self.0).data {
            Arc::make_mut(metadata.get_or_insert_with(Default::default)).near =
                Some((distance, point));
        }
        self
    }

    pub(crate) fn with_metadata(mut self, source: &Self) -> Self {
        if self.metadata().is_some() || source.metadata().is_some() {
            if let Data::Object { metadata, .. } = &mut Arc::make_mut(&mut self.0).data {
                *metadata = source.metadata().cloned();
            }
        }
        self
    }

    pub fn bytes(&self) -> usize {
        self.0.bytes
    }
    pub fn memory(&self) -> usize {
        self.0
            .memory
            .saturating_add(self.proximity().map_or(0, |(_, value)| value.0.memory))
            .saturating_add(
                self.fusion()
                    .and_then(|(_, details)| details.as_ref())
                    .map_or(0, |d| d.0.memory),
            )
    }
    pub fn cursor_bytes(&self) -> usize {
        self.0
            .budget
            .size(self, &mut std::collections::HashMap::new(), false)
            .saturating_sub(16)
    }

    pub fn owned(&self) -> Self {
        match self.0.budget.owned_copy() {
            Some(budget) => Self(Arc::new(Inner {
                data: self.0.data.clone(),
                bytes: self.bytes(),
                memory: self.memory(),
                depth: self.depth(),
                budget,
                source_bson: self.0.source_bson,
                array_set: self.0.array_set,
                has_missing: self.0.has_missing,
                classic_snapshot: self.0.classic_snapshot.clone(),
            })),
            None => self.clone(),
        }
    }

    pub fn cache_field(&self, name: impl AsRef<[u8]>) {
        let name = name.as_ref();
        if let Data::Object { index, fields, .. } = self.data() {
            if let Some(position) = index.get(name) {
                if self.0.budget.cache(*position, name) {
                    fields[*position].1.enable_cursor_cache();
                }
            }
        }
    }

    pub fn enable_cursor_cache(&self) {
        // A computed document already holds its child Values. Enable nested
        // BSON documents there as well as cached fields of backing BSON.
        // Keep one frame per level and visit shared containers only once.
        let mut visited = std::collections::HashSet::new();
        let mut pending = vec![(self, 0usize, None)];
        while let Some((value, index, cached)) = pending.last_mut() {
            let value = *value;
            if *index == 0 {
                if !visited.insert(value.identity()) {
                    pending.pop();
                    continue;
                }
                value.0.budget.enable();
                *cached = value.serialized_fields();
            }
            let child = match value.data() {
                Data::Array(values) => values.get(*index),
                Data::Object { fields, .. } => {
                    let position = cached
                        .as_ref()
                        .map_or(Some(*index), |indices| indices.get(*index).copied());
                    position
                        .and_then(|index| fields.get(index))
                        .map(|(_, child)| child)
                }
                _ => None,
            };
            *index += 1;
            if let Some(child) = child {
                if matches!(child.data(), Data::Array(_) | Data::Object { .. }) {
                    pending.push((child, 0, None));
                }
            } else {
                pending.pop();
            }
        }
    }
    /// None means every object field is evaluated; otherwise only listed
    /// fields are evaluated and the remaining fields retain backing BSON.
    pub fn serialized_fields(&self) -> Option<Vec<usize>> {
        self.0.budget.serialized_fields(self)
    }

    /// Replace evaluated children while preserving which object fields are
    /// copied directly from backing BSON during serialization.
    pub fn map_serialized_children(&self, mut map: impl FnMut(&Self) -> Self) -> Self {
        match self.data() {
            Data::Array(values) => Self::array(values.iter().map(map).collect()),
            Data::Object { fields, .. } => {
                let cached = self.serialized_fields();
                let fields = fields
                    .iter()
                    .enumerate()
                    .map(|(index, (name, value))| {
                        let value = if cached
                            .as_ref()
                            .is_none_or(|indices| indices.contains(&index))
                        {
                            map(value)
                        } else {
                            value.clone()
                        };
                        (name.clone(), value)
                    })
                    .collect();
                Self::build_object(fields, self.0.budget.clone())
            }
            _ => self.clone(),
        }
    }

    /// The classic serializer copies uncached BSON fields without descending
    /// into them. Computed containers and cached fields consume nesting levels.
    pub fn serialization_depth(&self) -> usize {
        fn children(value: &Value) -> Vec<&Value> {
            match value.data() {
                Data::Missing | Data::Scalar(_) => Vec::new(),
                Data::Array(values) => values.iter().collect(),
                Data::Object { fields, .. } => {
                    if let Some(cached) = value.serialized_fields() {
                        cached.into_iter().map(|index| &fields[index].1).collect()
                    } else {
                        fields.iter().map(|(_, value)| value).collect()
                    }
                }
            }
        }
        let mut memo = std::collections::HashMap::new();
        let mut pending = vec![(self, false)];
        while let Some((value, visited)) = pending.pop() {
            if memo.contains_key(&value.identity()) {
                continue;
            }
            let children = children(value);
            if !visited && !children.is_empty() {
                pending.push((value, true));
                pending.extend(children.into_iter().map(|child| (child, false)));
                continue;
            }
            let depth = children
                .iter()
                .map(|child| memo[&child.identity()] + 1)
                .max()
                .unwrap_or(usize::from(matches!(value.data(), Data::Object { .. })));
            memo.insert(value.identity(), depth);
        }
        memo[&self.identity()]
    }

    pub fn depth(&self) -> usize {
        self.0.depth
    }
    pub fn identity(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }

    pub fn get(&self, name: impl AsRef<[u8]>) -> Option<&Self> {
        let name = name.as_ref();
        let Data::Object { fields, index, .. } = self.data() else {
            return None;
        };
        Some(&fields[*index.get(name)?].1)
    }

    pub fn fields(&self) -> Option<&[(bson::FieldName, Self)]> {
        match self.data() {
            Data::Object { fields, .. } => Some(fields),
            _ => None,
        }
    }

    pub fn is_nullish(&self) -> bool {
        matches!(
            self.data(),
            Data::Missing | Data::Scalar(Bson::Null | Bson::Undefined)
        )
    }

    pub fn scalar(&self) -> Option<&Bson> {
        match self.data() {
            Data::Scalar(value) => Some(value),
            _ => None,
        }
    }

    /// Dates carry signed milliseconds. Both timestamp formats carry unsigned seconds.
    pub fn date_millis(&self) -> Option<i64> {
        match self.scalar()? {
            Bson::DateTime(date) => Some(date.timestamp_millis()),
            Bson::Timestamp(stamp) => Some(i64::from(stamp.time) * 1000),
            Bson::ObjectId(oid) => Some(oid.timestamp().timestamp_millis()),
            _ => None,
        }
    }

    pub fn check_size(&self, limit: Option<usize>) -> Result<()> {
        if limit.is_some_and(|limit| self.bytes() > limit) {
            return Err(Error::new(
                10334,
                "BSONObjectTooLarge",
                "expression output exceeds the BSON result limit",
            ));
        }
        Ok(())
    }

    /// Check the logical size before allocating a serialized representation.
    pub fn materialize(&self, limit: usize) -> Result<Bson> {
        self.check_size(Some(limit))?;
        Ok(match self.data() {
            Data::Missing => {
                return Err(Error::new(
                    2,
                    "BadValue",
                    "missing has no standalone BSON encoding",
                ))
            }
            Data::Scalar(value) => value.clone(),
            Data::Array(values) => Bson::Array(
                values
                    .iter()
                    .filter(|value| !value.is_missing())
                    .map(|value| value.materialize(limit))
                    .collect::<Result<_>>()?,
            ),
            Data::Object { fields, index, .. } if index.len() != fields.len() => {
                Bson::Document(Document::from_reply_fields(
                    fields
                        .iter()
                        .map(|(name, value)| Ok((name.clone(), value.materialize(limit)?)))
                        .collect::<Result<_>>()?,
                ))
            }
            Data::Object { fields, .. } => Bson::Document(
                fields
                    .iter()
                    .map(|(name, value)| Ok((name.clone(), value.materialize(limit)?)))
                    .collect::<Result<_>>()?,
            ),
        })
    }
}

fn scalar_memory(value: &Bson, bytes: usize) -> usize {
    let string = |length| if length <= 12 { 16 } else { 40 + length };
    match value {
        Bson::String(value) | Bson::Symbol(value) | Bson::JavaScriptCode(value) => {
            string(value.len())
        }
        Bson::RawString(value) => string(value.len()),
        Bson::RegularExpression(value) => string(value.pattern.len() + value.options.len() + 1),
        Bson::Binary(value) => {
            40 + value.bytes.len()
                + 4 * usize::from(value.subtype == bson::spec::BinarySubtype::BinaryOld)
        }
        Bson::Decimal128(_) => 48,
        Bson::JavaScriptCodeWithScope(_) | Bson::DbPointer(_) => 80 + bytes,
        Bson::RawLegacy(value) => match value.as_ref() {
            bson::RawLegacy::Symbol(value) | bson::RawLegacy::JavaScriptCode(value) => {
                string(value.len())
            }
            bson::RawLegacy::RegularExpression { pattern, options } => {
                string(pattern.len() + options.len() + 1)
            }
            bson::RawLegacy::BinaryOld(value) => 40 + value.len(),
            bson::RawLegacy::JavaScriptCodeWithScope { .. } | bson::RawLegacy::DbPointer { .. } => {
                80 + bytes
            }
        },
        _ => 16,
    }
}

// JavaScript scopes remain opaque scalar BSON values, but still contribute
// their container nesting to the final document depth.
fn bson_depth(value: &Bson) -> usize {
    match value {
        Bson::Document(document) => 1 + document.values().map(bson_depth).max().unwrap_or(0),
        Bson::Array(values) => 1 + values.iter().map(bson_depth).max().unwrap_or(0),
        value if crate::legacy_value::scope(value).is_some() => {
            1 + crate::legacy_value::scope(value)
                .unwrap()
                .1
                .values()
                .map(bson_depth)
                .max()
                .unwrap_or(0)
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::{doc, spec::BinarySubtype, Binary, JavaScriptCodeWithScope, Regex};

    #[test]
    fn raw_string_bytes_sizes_and_shared_spills_survive_materialization() {
        for bytes in [vec![0xff], vec![0x80, 0, 0xc3], vec![0xff; 1024]] {
            let bson = Bson::RawString(bytes.clone());
            let value = Value::from_bson(bson.clone()).unwrap();
            assert_eq!(value.bytes(), 5 + bytes.len());
            let shared = Value::array(vec![value.clone(), value]);
            let restored = storage::decode(&storage::serialize(&shared).unwrap()).unwrap();
            assert_eq!(
                restored.materialize(crate::MAX_BSON_BYTES).unwrap(),
                Bson::Array(vec![bson.clone(), bson])
            );
            assert_eq!(restored.bytes(), shared.bytes());
            assert_eq!(
                restored.expression_memory(true),
                shared.expression_memory(true)
            );
        }
    }

    #[test]
    fn missing_array_slots_survive_spilling_and_only_disappear_from_bson_views() {
        let value = Value::array(vec![Value::int32(1), Value::missing(), Value::int32(3)]);
        for value in [
            value.clone(),
            value.owned(),
            storage::decode(&storage::serialize(&value).unwrap()).unwrap(),
        ] {
            let Data::Array(values) = value.data() else {
                panic!("array")
            };
            assert_eq!(values.len(), 3);
            assert!(values[1].is_missing());
            assert!(value.has_missing_slots());
            assert_eq!(value.expression_memory(true), 104);
            let expected = Bson::Array(vec![1.into(), 3.into()]);
            assert_eq!(value.materialize(1024).unwrap(), expected);
            assert_eq!(
                value.bytes(),
                crate::expression::value_size(&expected).unwrap()
            );
            let view = value.without_missing_slots();
            assert!(!view.has_missing_slots());
            let Data::Array(values) = view.data() else {
                panic!("array")
            };
            assert_eq!(values.len(), 2);
        }
    }

    #[test]
    fn deep_shared_intermediates_measure_and_drop_without_recursion_or_leaks() {
        std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(|| {
                let leaf = Value::from_bson(Bson::String("retained".into())).unwrap();
                let weak_leaf = Arc::downgrade(&leaf.0);
                let mut value = leaf.clone();
                for _ in 0..20_000 {
                    value = Value::object(vec![
                        ("a".into(), value.clone()),
                        ("b".into(), Value::array(vec![value])),
                    ]);
                }
                assert_eq!(value.serialization_depth(), 40_000);
                assert_eq!(value.expression_memory(true), usize::MAX);
                let converted = value.native_copy();
                assert_eq!(converted.expression_memory(false), usize::MAX);
                drop(converted);
                let weak_root = Arc::downgrade(&value.0);
                let retained = value.clone();
                drop(value);
                assert!(weak_root.upgrade().is_some());
                drop(retained);
                assert!(weak_root.upgrade().is_none());
                assert_eq!(Arc::strong_count(&leaf.0), 1);
                drop(leaf);
                assert!(weak_leaf.upgrade().is_none());
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn source_expression_ownership_preserves_the_cache_at_evaluation_time() {
        let input = Value::from_document(doc! { "a": "x".repeat(1024) }).unwrap();
        let original = input.cursor_bytes();
        input.cache_field("a");
        assert_eq!(input.cursor_bytes(), original);
        input.enable_cursor_cache();
        let before = input.owned();
        input.cache_field("a");
        let after = input.owned();
        assert_eq!(before.cursor_bytes(), original);
        assert!(after.cursor_bytes() > original);
        assert_eq!(before.bytes(), after.bytes());
        let charged = after.cursor_bytes();
        after.cache_field("a");
        after.cache_field("missing");
        assert_eq!(after.cursor_bytes(), charged);
    }

    #[test]
    fn cursor_accounting_memoizes_shared_intermediates_and_saturates() {
        let mut value = Value::from_bson(Bson::String("x".repeat(1024))).unwrap();
        for _ in 0..80 {
            value = Value::object(vec![
                ("left".into(), value.clone()),
                ("right".into(), value),
            ]);
            value = Value::array(vec![value.clone(), value]);
        }
        assert!(value.cursor_bytes() > usize::MAX / 2);
    }

    #[test]
    fn logical_sizes_preserve_bson_types_and_reject_overflow_before_materialization() {
        let document = doc! {
            "array": [1, 2_i64, "é", Bson::Null],
            "regex": Bson::RegularExpression(Regex { pattern: "x".into(), options: "miim".into() }),
            "old_binary": Bson::Binary(Binary { subtype: BinarySubtype::BinaryOld, bytes: vec![0, 1, 2] }),
            "scope": Bson::JavaScriptCodeWithScope(JavaScriptCodeWithScope { code: "x".into(), scope: doc! { "a": [1, { "x": 2 }] } }),
            "raw_scope": Bson::RawLegacy(Box::new(bson::RawLegacy::JavaScriptCodeWithScope { code: vec![255], scope: doc! { "a": [1, { "x": 2 }] } })),
        };
        let value = Value::from_document(document.clone()).unwrap();
        let bytes = crate::codec::encode(&document).unwrap();
        assert_eq!(value.bytes(), bytes.len());
        assert_eq!(value.depth(), 4);
        let Bson::Document(roundtrip) = value.materialize(bytes.len()).unwrap() else {
            panic!()
        };
        assert_eq!(crate::codec::encode(&roundtrip).unwrap(), bytes);
        assert_eq!(value.materialize(bytes.len() - 1).unwrap_err().code, 10334);
        let mut repeated = value;
        for _ in 0..80 {
            repeated = Value::array(vec![repeated.clone(), repeated]);
        }
        assert_eq!(repeated.bytes(), usize::MAX);
        assert_eq!(
            repeated
                .materialize(crate::MAX_BSON_BYTES)
                .unwrap_err()
                .code,
            10334
        );
    }
}
