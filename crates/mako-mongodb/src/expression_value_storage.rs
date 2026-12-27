//! Bounded trial-result storage. Encode each shared node once, preserving the
//! value graph and cursor accounting without materializing oversized BSON.
use super::*;
use bson::doc;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};

pub(crate) enum Row {
    Memory(Box<[u8]>),
    Disk { offset: u64, length: usize },
}

pub(crate) struct Rows {
    memory: usize,
    limit: usize,
    file: Option<File>,
}

impl Rows {
    pub fn new() -> Self {
        Self {
            memory: 0,
            limit: 8 * 1024 * 1024,
            file: None,
        }
    }

    // Only the bounded plan-selection period appends results. Continuing the
    // winning executor returns values directly and never extends this file.
    pub fn push(&mut self, value: &Value) -> Result<Row> {
        let mut bytes = Vec::new();
        encode(value, &mut HashMap::new(), &mut bytes)?;
        if bytes.len() <= self.limit.saturating_sub(self.memory) {
            self.memory += bytes.len();
            return Ok(Row::Memory(bytes.into_boxed_slice()));
        }
        if self.file.is_none() {
            self.file = Some(tempfile::tempfile().map_err(invalid)?);
        }
        let file = self.file.as_mut().unwrap();
        let offset = file.seek(SeekFrom::End(0)).map_err(invalid)?;
        file.write_all(&bytes).map_err(invalid)?;
        Ok(Row::Disk {
            offset,
            length: bytes.len(),
        })
    }

    pub fn take(&mut self, row: Row) -> Result<Value> {
        let bytes = match row {
            Row::Memory(bytes) => {
                self.memory -= bytes.len();
                bytes
            }
            Row::Disk { offset, length } => {
                let file = self.file.as_mut().expect("spilled value owns its file");
                file.seek(SeekFrom::Start(offset)).map_err(invalid)?;
                let mut bytes = vec![0; length];
                file.read_exact(&mut bytes).map_err(invalid)?;
                bytes.into_boxed_slice()
            }
        };
        decode(&bytes)
    }

    pub fn discard(&mut self, row: Row) {
        if let Row::Memory(bytes) = row {
            self.memory -= bytes.len();
        }
    }
}

/// Serialize a shared value without expanding repeated container nodes.
pub(crate) fn serialize(value: &Value) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    encode(value, &mut HashMap::new(), &mut bytes)?;
    Ok(bytes)
}

fn encode(value: &Value, nodes: &mut HashMap<usize, i64>, bytes: &mut Vec<u8>) -> Result<i64> {
    if let Some(index) = nodes.get(&value.identity()) {
        return Ok(*index);
    }
    let mut record = match value.data() {
        Data::Missing => doc! {"kind": 3},
        Data::Scalar(scalar) => doc! {"kind": 0, "value": scalar.clone()},
        Data::Array(values) => {
            let children = values
                .iter()
                .map(|value| encode(value, nodes, bytes))
                .collect::<Result<Vec<_>>>()?;
            doc! {"kind": 1, "children": children}
        }
        Data::Object { fields, .. } => {
            let children = fields
                .iter()
                .map(|(name, value)| Ok((name.clone(), Bson::Int64(encode(value, nodes, bytes)?))))
                .collect::<Result<Document>>()?;
            doc! {"kind": 2, "children": children}
        }
    };
    record.insert("budget", value.0.budget.snapshot());
    record.insert("source_bson", value.0.source_bson);
    record.insert("array_set", value.0.array_set);
    if let Some(key) = value.index_key() {
        record.insert("index_key", encode(key, nodes, bytes)?);
    }
    if let Some(key) = value.sort_key() {
        record.insert("sort_key", encode(key, nodes, bytes)?);
    }
    if let Some(id) = value.record_id() {
        record.insert("record_id", id);
    }
    if let Some(score) = value.text_score() {
        record.insert("text_score", score);
    }
    if let Some((score, details)) = value.fusion() {
        record.insert("fusion_score", *score);
        if let Some(details) = details {
            record.insert("fusion_details", encode(details, nodes, bytes)?);
        }
    }
    if let Some(random) = value.rand_val() {
        record.insert("rand_val", random);
    }
    if let Some((distance, location)) = value.proximity() {
        record.insert("distance", *distance);
        record.insert("location", encode(location, nodes, bytes)?);
    }
    record.insert(
        "classic_snapshot",
        value
            .0
            .classic_snapshot
            .get()
            .map(|size| Bson::Int64(*size as i64))
            .unwrap_or(Bson::Null),
    );
    let encoded = crate::codec::encode(&record).map_err(invalid)?;
    bytes.extend_from_slice(&encoded);
    let index = nodes.len() as i64;
    nodes.insert(value.identity(), index);
    Ok(index)
}

pub(crate) fn decode(mut bytes: &[u8]) -> Result<Value> {
    let mut nodes: Vec<Value> = Vec::new();
    while !bytes.is_empty() {
        let header: [u8; 4] = bytes
            .get(..4)
            .ok_or_else(|| invalid("truncated record"))?
            .try_into()
            .unwrap();
        let length = i32::from_le_bytes(header) as usize;
        if length < 5 || length > bytes.len() {
            return Err(invalid("invalid record length"));
        }
        let record = crate::codec::decode(&bytes[..length]).map_err(invalid)?;
        bytes = &bytes[length..];
        let child = |index: &Bson| -> Result<Value> {
            index
                .as_i64()
                .and_then(|index| nodes.get(index as usize))
                .cloned()
                .ok_or_else(|| invalid("invalid node reference"))
        };
        let mut value = match record.get_i32("kind").map_err(invalid)? {
            0 => Value::from_bson(
                record
                    .get("value")
                    .ok_or_else(|| invalid("missing scalar"))?
                    .clone(),
            )?,
            1 => Value::array(
                record
                    .get_array("children")
                    .map_err(invalid)?
                    .iter()
                    .map(child)
                    .collect::<Result<_>>()?,
            ),
            2 => Value::object(
                record
                    .get_document("children")
                    .map_err(invalid)?
                    .iter()
                    .map(|(name, index)| Ok((name.clone(), child(index)?)))
                    .collect::<Result<_>>()?,
            ),
            3 => Value::missing(),
            _ => return Err(invalid("invalid node kind")),
        };
        if let Some(key) = record.get("index_key") {
            value = value.with_index_key(child(key)?);
        }
        if let Some(key) = record.get("sort_key") {
            value = value.with_sort_key(child(key)?);
        }
        if let Some(id @ (Bson::Int64(_) | Bson::Binary(_))) = record.get("record_id") {
            value = value.with_record_id(id.clone());
        }
        if let Ok(score) = record.get_f64("text_score") {
            value = value.with_text_score(Some(score));
        }
        if let Ok(score) = record.get_f64("fusion_score") {
            let details = record.get("fusion_details").map(child).transpose()?;
            value = value.with_fusion(score, details);
        }
        if let Ok(random) = record.get_f64("rand_val") {
            value = value.with_rand_val(Some(random));
        }
        if let Ok(distance) = record.get_f64("distance") {
            let location = record
                .get("location")
                .ok_or_else(|| invalid("missing location metadata"))?;
            value = value.with_proximity(distance, child(location)?);
        }
        Arc::get_mut(&mut value.0).unwrap().budget =
            Budget::restore(record.get_document("budget").map_err(invalid)?)?;
        Arc::get_mut(&mut value.0).unwrap().source_bson =
            record.get_bool("source_bson").map_err(invalid)?;
        Arc::get_mut(&mut value.0).unwrap().array_set =
            record.get_bool("array_set").map_err(invalid)?;
        if let Some(Bson::Int64(size)) = record.get("classic_snapshot") {
            Arc::get_mut(&mut value.0).unwrap().classic_snapshot = OnceLock::from(*size as usize);
        }
        nodes.push(value);
    }
    nodes.pop().ok_or_else(|| invalid("empty value graph"))
}

pub(super) fn invalid(error: impl std::fmt::Display) -> Error {
    Error::new(1, "InternalError", format!("trial value storage: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_metadata_round_trips_separately_from_user_fields() {
        let original = doc! {"$recordId":"field","k":"literal"};
        let row = Value::from_document(original.clone())
            .unwrap()
            .with_record_id(Bson::Int64(12345))
            .with_index_key(Value::from_document(doc! {"k":3}).unwrap())
            .with_sort_key(Value::from_bson(Bson::Array(vec![1.into(), Bson::Null])).unwrap());
        let restored = decode(&serialize(&row).unwrap()).unwrap();
        assert_eq!(restored.record_id(), Some(&Bson::Int64(12345)));
        assert_eq!(
            restored.index_key().unwrap().materialize(1024).unwrap(),
            Bson::Document(doc! {"k":3})
        );
        assert_eq!(
            restored.sort_key().unwrap().materialize(1024).unwrap(),
            Bson::Array(vec![1.into(), Bson::Null])
        );
        assert_eq!(
            restored.materialize(1024).unwrap(),
            Bson::Document(original)
        );
    }

    #[test]
    fn spilled_graph_preserves_sharing_layout_and_values() {
        let source = Value::from_document(doc! {"value": "x".repeat(4096), "regex": bson::Regex {pattern: "x".into(), options: "mi".into()}}).unwrap();
        source.enable_cursor_cache();
        source.cache_field("value");
        let owned = source.owned();
        let mut value = Value::array(vec![source.clone(), owned]);
        for _ in 0..24 {
            value = Value::array(vec![value.clone(), value]);
        }
        assert!(value.bytes() > 16 * 1024 * 1024);
        let expected_memory = value.cursor_bytes();
        let mut rows = Rows::new();
        rows.limit = 1;
        let row = rows.push(&value).unwrap();
        assert!(matches!(row, Row::Disk { .. }));
        assert!(rows.file.as_ref().unwrap().metadata().unwrap().len() < 16 * 1024);
        let restored = rows.take(row).unwrap();
        assert_eq!(restored.bytes(), value.bytes());
        assert_eq!(restored.cursor_bytes(), expected_memory);
        let mut current = &restored;
        for _ in 0..24 {
            let Data::Array(children) = current.data() else {
                panic!()
            };
            assert_eq!(children[0].identity(), children[1].identity());
            current = &children[0];
        }
        let Data::Array(children) = current.data() else {
            panic!()
        };
        assert_eq!(
            crate::codec::encode(&match children[0].materialize(8192).unwrap() {
                Bson::Document(document) => document,
                _ => panic!(),
            })
            .unwrap(),
            crate::codec::encode(&match source.materialize(8192).unwrap() {
                Bson::Document(document) => document,
                _ => panic!(),
            })
            .unwrap()
        );
        assert_eq!(rows.memory, 0);
        rows.limit = 8192;
        let row = rows.push(&source).unwrap();
        assert!(matches!(row, Row::Memory(_)));
        rows.discard(row);
        assert_eq!(rows.memory, 0);
    }
}
