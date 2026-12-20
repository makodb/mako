//! Blocking aggregation sort. Rows stay shared until an anonymous spill run is
//! needed; the output stream releases sorted rows as downstream stages consume.
use crate::{
    error::{Error, Result},
    expression::{compare_values, field_path, Dependencies, Expression, MAX_RESULT_BYTES},
    expression_value::{Data, Value},
    selection_order::{order_top, retain_top},
    sort::Sort,
};
use bson::{Bson, Document};
use std::{
    cmp::Ordering,
    collections::{BTreeSet, VecDeque},
    fs::File,
    io::{BufReader, BufWriter, Read, Seek, Write},
};

const MEMORY_LIMIT: usize = 100 * 1024 * 1024;
const SPILL_BYTES: usize = 32 * 1024 * 1024;
const INTERNAL_BYTES: usize = 125 * 1024 * 1024;

pub(super) struct Sorting {
    pattern: Sort,
    signature: Vec<(Vec<bson::FieldName>, bool)>,
    unavailable_metadata: bool,
    has_metadata: bool,
    ranked_shared_prefix: bool,
    pub top: Option<u64>,
    rows: Vec<Record>,
    bytes: usize,
    runs: Vec<Option<Run>>,
    output: Option<Output>,
    allow_disk: bool,
    returned: u64,
    memory_limit: usize,
    encoded_keys: bool,
    shared_spill: bool,
    pub(super) input_bytes: i64,
    pub(super) spills: i64,
    pub(super) spilled_bytes: i64,
}

struct Record {
    key: Vec<Value>,
    row: Value,
    bytes: usize,
}

enum Output {
    Memory(VecDeque<Record>),
    Disk(Run),
}

impl Sorting {
    pub fn parse(operand: &Bson, allow_disk: bool) -> Result<Self> {
        Self::parse_stage(operand, allow_disk, None)
    }

    pub(super) fn parse_stage(
        operand: &Bson,
        allow_disk: bool,
        context: Option<&crate::expression::Context>,
    ) -> Result<Self> {
        let document = operand.as_document().ok_or_else(|| {
            Error::new(
                15973,
                "Location15973",
                "the $sort key specification must be an object",
            )
        })?;
        if document.is_empty() {
            return Err(Error::new(
                15976,
                "Location15976",
                "$sort stage must have at least one sort key",
            ));
        }
        Self::parse_pattern(document, allow_disk, context)
    }

    pub fn accumulator_pattern(document: &Document) -> Result<Self> {
        // Ranked accumulators accept an empty pattern, making all keys equal.
        Self::parse_pattern(document, false, None)
    }

    pub fn directions(&self) -> impl Iterator<Item = bool> + '_ {
        self.pattern.fields.iter().map(|(_, ascending)| *ascending)
    }

    fn parse_pattern(
        document: &Document,
        allow_disk: bool,
        context: Option<&crate::expression::Context>,
    ) -> Result<Self> {
        let mut fields = Vec::new();
        let mut signature = Vec::new();
        let mut unavailable_metadata = false;
        let mut has_metadata = false;
        // A natural scan is a find option, not a pipeline sort pattern.
        for (name, direction) in document {
            if let Bson::Document(meta) = direction {
                if meta.keys().next().and_then(bson::FieldName::as_str) != Some("$meta") {
                    return Err(Error::new(
                        17312,
                        "Location17312",
                        "$meta is the only expression supported by $sort right now",
                    ));
                }
                if meta.len() != 1 {
                    return Err(Error::new(
                        9,
                        "FailedToParse",
                        "Cannot have additional keys in a $meta sort specification",
                    ));
                }
                let name = match meta.get_str("$meta").ok() {
                    Some("geoNearDistance") if context.is_some_and(|c| c.proximity()) => {
                        "geoNearDistance"
                    }
                    Some("textScore") if context.is_some_and(|c| c.api_strict()) => {
                        return Err(Error::new(
                            323,
                            "APIStrictError",
                            "Provided apiStrict is true with an unstable meta field \"textScore\"",
                        ))
                    }
                    Some("textScore") if context.is_some_and(|c| c.text_score()) => "textScore",
                    Some("geoNearPoint") => return Err(crate::sort::illegal_point_sort()),
                    Some(name @ ("textScore" | "geoNearDistance")) => {
                        unavailable_metadata = true;
                        name
                    }
                    Some("randVal") => "randVal",
                    Some("searchScore" | "vectorSearchScore" | "score") => {
                        return Err(Error::new(
                            224,
                            "QueryFeatureNotAllowed",
                            "sort metadata feature is unavailable",
                        ))
                    }
                    _ => return Err(Error::new(31138, "Location31138", "illegal $meta sort")),
                };
                has_metadata = true;
                signature.push((vec!["\0meta".into(), name.into()], false));
                continue;
            }
            let ascending = crate::sort::ascending(name, direction)?;
            let path = field_path(name)?;
            signature.push((path.clone(), ascending));
            fields.push((path, ascending));
        }
        let mut prefixes = BTreeSet::new();
        let ranked_shared_prefix = fields
            .iter()
            .any(|(path, _)| !prefixes.insert(path[0].clone()));
        let pattern = Sort {
            fields,
            natural_reverse: None,
        };
        pattern.validate_collection()?;
        Ok(Self {
            pattern,
            signature,
            unavailable_metadata,
            has_metadata,
            ranked_shared_prefix,
            top: None,
            rows: Vec::new(),
            bytes: 0,
            runs: Vec::new(),
            output: None,
            allow_disk,
            returned: 0,
            memory_limit: MEMORY_LIMIT,
            encoded_keys: false,
            shared_spill: false,
            input_bytes: 0,
            spills: 0,
            spilled_bytes: 0,
        })
    }

    pub fn validate(&self) -> Result<()> {
        self.pattern.validate_collection()?;
        if self.unavailable_metadata {
            if self
                .signature
                .iter()
                .any(|(path, _)| path == &["\0meta", "textScore"])
            {
                return Err(Error::new(
                    40218,
                    "Location40218",
                    "query requires text score metadata, but it is not available",
                )
                .with_context(
                    "Failed to determine whether query system can provide a DISTINCT_SCAN grouping",
                ));
            }
            return Err(Error::new(
                40218,
                "Location40218",
                "sort metadata is unavailable",
            ));
        }
        Ok(())
    }

    pub fn dependencies(&self, dependencies: &mut Dependencies) {
        dependencies.text_score |= self
            .signature
            .iter()
            .any(|(path, _)| path[0] == "\0meta" && path[1] == "textScore");
        for (path, _) in &self.pattern.fields {
            let end = path
                .iter()
                .position(|part| part.bytes().all(|c| c.is_ascii_digit()))
                .unwrap_or(path.len())
                .max(1);
            dependencies.insert(&path[..end]);
        }
    }

    pub fn paths(&self) -> impl Iterator<Item = &[bson::FieldName]> {
        self.pattern.fields.iter().map(|(path, _)| path.as_slice())
    }

    pub fn same_pattern(&self, other: &Self) -> bool {
        self.signature == other.signature
    }

    pub(super) fn provides_order(&self, other: &Self) -> bool {
        !self.has_metadata && !other.has_metadata && self.signature.starts_with(&other.signature)
    }

    pub fn key(&self, row: &Value) -> Result<Vec<Value>> {
        let mut keys = self.key_from_row(row, false)?;
        if self.has_metadata {
            for (index, (path, _)) in self.signature.iter().enumerate() {
                if path[0] == "\0meta" {
                    let number = match path[1].as_str() {
                        Some("geoNearDistance") => row.proximity().map(|(distance, _)| *distance),
                        Some("textScore") => row.text_score(),
                        _ => row.rand_val(),
                    };
                    let key = number.map_or(Bson::Null, Bson::Double);
                    keys.insert(index, Value::from_bson(key)?);
                }
            }
        }
        Ok(keys)
    }

    fn key_from_row(&self, row: &Value, ranked: bool) -> Result<Vec<Value>> {
        let mut keys = Vec::new();
        for (path, _) in &self.pattern.fields {
            let mut value = Some(row);
            for part in path {
                if value.is_some_and(|value| matches!(value.data(), Data::Array(_))) {
                    return self.array_key(row, ranked);
                }
                value = value.and_then(|value| value.get(part));
            }
            if value.is_some_and(|value| matches!(value.data(), Data::Array(_))) {
                return self.array_key(row, ranked);
            }
            keys.push(value.cloned().unwrap_or_else(Value::null));
        }
        Ok(keys)
    }

    pub fn requires_classic_group(&self) -> bool {
        self.has_metadata
    }

    pub fn ranked_key(&self, row: &Value, classic: bool) -> Result<Vec<Value>> {
        if !classic {
            // Independent paths use field traversal. Shared prefixes require
            // the full key generator, including numeric array positions.
            return self.key_from_row(row, true);
        }
        // Classic ranked grouping first evaluates each sort field as an
        // expression. The resulting arrays are independent key components.
        let values = self
            .pattern
            .fields
            .iter()
            .map(|(path, _)| {
                Expression::field(path.clone())
                    .evaluate(row, None)
                    .map(|value| value.unwrap_or_else(Value::null))
            })
            .collect::<Result<Vec<_>>>()?;
        if !values
            .iter()
            .any(|value| matches!(value.data(), Data::Array(_)))
        {
            return Ok(values);
        }
        let fields: Vec<_> = values
            .into_iter()
            .enumerate()
            .map(|(index, value)| (index.to_string().into(), value))
            .collect();
        let pattern = Sort {
            fields: self
                .pattern
                .fields
                .iter()
                .enumerate()
                .map(|(index, (_, ascending))| (vec![index.to_string().into()], *ascending))
                .collect(),
            natural_reverse: None,
        };
        let Bson::Document(document) = Value::object(fields).materialize(MAX_RESULT_BYTES)? else {
            unreachable!()
        };
        pattern
            .key(&document)?
            .into_iter()
            .map(Value::from_bson)
            .collect()
    }

    fn array_key(&self, row: &Value, ranked: bool) -> Result<Vec<Value>> {
        // The reference serializes the complete top-level fields containing
        // sort paths, so aliases in distinct fields remain parallel arrays.
        let names: BTreeSet<_> = self
            .pattern
            .fields
            .iter()
            .map(|(path, _)| &path[0])
            .collect();
        let subset = Value::object(
            names
                .into_iter()
                .filter_map(|name| row.get(name).map(|value| (name.clone(), value.clone())))
                .collect(),
        );
        let Bson::Document(document) = subset.materialize(MAX_RESULT_BYTES)? else {
            unreachable!()
        };
        let key = if ranked {
            self.pattern
                .ranked_key(&document, self.ranked_shared_prefix)?
        } else {
            self.pattern.key(&document)?
        };
        key.into_iter().map(Value::from_bson).collect()
    }

    fn compare(&self, left: &Record, right: &Record) -> Result<Ordering> {
        crate::session_cache::check_interrupt()?;
        for ((left, right), (_, ascending)) in left.key.iter().zip(&right.key).zip(&self.signature)
        {
            let order = if self.encoded_keys {
                let (Data::Scalar(Bson::Binary(left)), Data::Scalar(Bson::Binary(right))) =
                    (left.data(), right.data())
                else {
                    unreachable!("encoded sort key")
                };
                left.bytes.cmp(&right.bytes)
            } else {
                compare_values(left, right)?
            };
            if order != Ordering::Equal {
                return Ok(if *ascending { order } else { order.reverse() });
            }
        }
        Ok(Ordering::Equal)
    }

    pub fn push(&mut self, row: Value) -> Result<()> {
        let key = self.key(&row)?;
        self.push_keyed(row, key)
    }

    pub fn push_keyed(&mut self, row: Value, key: Vec<Value>) -> Result<()> {
        if self.top == Some(0) {
            return Ok(());
        }
        let bytes = key.iter().fold(row.memory(), |bytes, value| {
            bytes.saturating_add(value.memory())
        });
        let incoming = Record { key, row, bytes };
        self.input_bytes = self.input_bytes.saturating_add(bytes as i64);
        let mut rows = std::mem::take(&mut self.rows);
        let limit = self.top.and_then(|n| usize::try_from(n).ok());
        let displaced = retain_top(&mut rows, incoming, limit, &|left, right| {
            self.compare(left, right)
        })?;
        self.rows = rows;
        self.bytes = self.bytes.saturating_add(bytes) - displaced.map_or(0, |record| record.bytes);
        let threshold = if self.allow_disk {
            SPILL_BYTES.min(self.memory_limit)
        } else {
            self.memory_limit
        };
        if self.bytes > threshold {
            if !self.allow_disk {
                return Err(Error::new(
                    292,
                    "QueryExceededMemoryLimitNoDiskUseAllowed",
                    "sort exceeded its memory limit without disk use",
                ));
            }
            self.order()?;
            self.spill()?;
        }
        Ok(())
    }

    fn order(&mut self) -> Result<()> {
        let mut rows = std::mem::take(&mut self.rows);
        // Equal sort keys can still have distinct outputs, especially
        // when a window's inner ordering uses a different set of fields.
        let compare = |a: &Record, b: &Record| self.compare(a, b);
        order_top(
            &mut rows,
            self.top.and_then(|n| usize::try_from(n).ok()),
            &compare,
        )?;
        self.rows = rows;
        Ok(())
    }

    fn spill(&mut self) -> Result<()> {
        let shared = self.shared_spill
            || self.rows.iter().any(|record| {
                record.row.rand_val().is_some()
                    || record.row.text_score().is_some()
                    || record.row.proximity().is_some()
                    || record.row.index_key().is_some()
                    || record.row.sort_key().is_some()
                    || record.row.record_id().is_some()
                    || record.row.has_missing_slots()
                    || record.key.iter().any(Value::has_missing_slots)
            });
        let mut writer = Writer::new(shared, !self.shared_spill)?;
        for row in self.rows.drain(..) {
            writer.push(&row)?;
        }
        self.rows = Vec::new();
        self.bytes = 0;
        let mut run = writer.finish()?;
        if crate::explain::Execution::active() {
            let bytes = run.file.get_ref().metadata().map_err(io)?.len() as i64;
            self.spills += 1;
            self.spilled_bytes = self.spilled_bytes.saturating_add(bytes);
            crate::explain::sort_spilled(bytes);
        }
        let mut level = 0;
        loop {
            if self.runs.len() == level {
                self.runs.push(None);
            }
            match self.runs[level].take() {
                None => {
                    self.runs[level] = Some(run);
                    break;
                }
                Some(previous) => {
                    run = self.merge(previous, run)?;
                    level += 1;
                }
            }
        }
        Ok(())
    }

    fn merge(&self, mut left: Run, mut right: Run) -> Result<Run> {
        let mut writer = Writer::new(
            self.shared_spill || left.shared || right.shared,
            !self.shared_spill,
        )?;
        let mut a = left.next()?;
        let mut b = right.next()?;
        while a.is_some() || b.is_some() {
            if self.top.is_some_and(|top| writer.count as u64 >= top) {
                break;
            }
            let from_left = match (&a, &b) {
                (Some(a), Some(b)) => self.compare(a, b)? != Ordering::Greater,
                (Some(_), None) => true,
                _ => false,
            };
            if from_left {
                writer.push(a.as_ref().unwrap())?;
                a = left.next()?;
            } else {
                writer.push(b.as_ref().unwrap())?;
                b = right.next()?;
            }
        }
        writer.finish()
    }

    pub fn finish(&mut self) -> Result<()> {
        if self.output.is_some() {
            return Ok(());
        }
        self.order()?;
        if self.runs.is_empty() {
            self.output = Some(Output::Memory(std::mem::take(&mut self.rows).into()));
        } else {
            self.spill()?;
            let mut result = None;
            for index in 0..self.runs.len() {
                if let Some(run) = self.runs[index].take() {
                    result = Some(match result {
                        None => run,
                        Some(previous) => self.merge(previous, run)?,
                    });
                }
            }
            self.output = Some(Output::Disk(result.unwrap()));
        }
        Ok(())
    }

    fn next_record(&mut self) -> Result<Option<Record>> {
        crate::session_cache::check_interrupt()?;
        let record = match &mut self.output {
            Some(Output::Memory(rows)) => rows.pop_front().inspect(|row| self.bytes -= row.bytes),
            Some(Output::Disk(run)) => run.next()?,
            None => None,
        };
        if record.is_some() {
            self.returned += 1;
        }
        Ok(record)
    }

    pub fn next(&mut self) -> Result<Option<Value>> {
        Ok(self.next_record()?.map(|record| record.row))
    }

    pub(super) fn next_keyed(&mut self) -> Result<Option<(Vec<Value>, Value)>> {
        Ok(self.next_record()?.map(|record| (record.key, record.row)))
    }

    pub(super) fn next_sample(&mut self) -> Result<Option<Value>> {
        Ok(self.next_record()?.map(|record| {
            let Data::Scalar(Bson::Double(key)) = record.key[0].data() else {
                unreachable!("sample keys are random doubles");
            };
            record.row.with_rand_val(Some(*key))
        }))
    }

    pub fn use_shared_spill(&mut self, memory_limit: usize) {
        self.shared_spill = true;
        self.memory_limit = self.memory_limit.min(memory_limit);
    }

    pub fn use_encoded_keys(&mut self) {
        self.encoded_keys = true;
    }

    pub fn allows_disk(&self) -> bool {
        self.allow_disk
    }

    pub(super) fn diagnostic_pattern(&self) -> Document {
        use bson::FieldPath;
        self.signature
            .iter()
            .enumerate()
            .map(|(i, (path, ascending))| {
                if path[0] == "\0meta" {
                    (
                        bson::FieldName::from(format!("$computed{i}")),
                        Bson::Document(bson::doc! {"$meta":path[1].as_str().unwrap()}),
                    )
                } else {
                    (
                        path.join_names("."),
                        Bson::Int32(if *ascending { 1 } else { -1 }),
                    )
                }
            })
            .collect()
    }

    pub fn index_pattern(&self) -> Option<&Sort> {
        (!self.has_metadata).then_some(&self.pattern)
    }

    pub fn ordered_limit_exhausted(&self) -> bool {
        self.top.is_some_and(|top| self.returned >= top)
    }

    pub fn accept_ordered(&mut self) -> bool {
        if self.ordered_limit_exhausted() {
            return false;
        }
        self.returned += 1;
        true
    }

    pub fn identifier_limit_exhausted(&self) -> bool {
        !self.has_metadata
            && self.pattern.sorts_identifier()
            && self.top.is_some_and(|top| self.returned >= top)
    }

    pub fn identifier_direction(&self) -> Option<bool> {
        (crate::collation::matches_identifier()
            && !self.has_metadata
            && self.pattern.sorts_identifier())
        .then(|| !self.pattern.fields[0].1)
    }

    pub fn accept_identifier(&mut self) -> bool {
        if self.identifier_limit_exhausted() {
            return false;
        }
        self.returned += 1;
        true
    }

    pub fn clear(&mut self) {
        self.rows = Vec::new();
        self.runs = Vec::new();
        self.output = None;
        self.bytes = 0;
    }

    #[cfg(test)]
    pub fn retained_bytes(&self) -> usize {
        self.bytes
            .saturating_add(self.runs.len() * 8192)
            .saturating_add(if matches!(self.output, Some(Output::Disk(_))) {
                8192
            } else {
                0
            })
    }
}

struct Writer {
    shared: bool,
    bounded: bool,
    file: BufWriter<File>,
    count: usize,
}
struct Run {
    shared: bool,
    file: BufReader<File>,
    remaining: usize,
}
fn io(error: impl std::fmt::Display) -> Error {
    Error::new(1, "InternalError", format!("aggregate sort spill: {error}"))
}
impl Writer {
    fn new(shared: bool, bounded: bool) -> Result<Self> {
        Ok(Self {
            shared,
            bounded,
            file: BufWriter::new(tempfile::tempfile().map_err(io)?),
            count: 0,
        })
    }
    fn push(&mut self, record: &Record) -> Result<()> {
        crate::session_cache::check_interrupt()?;
        if self.bounded
            && (record.row.bytes() > INTERNAL_BYTES
                || Value::object(vec![("k".into(), Value::array(record.key.clone()))]).bytes()
                    > INTERNAL_BYTES)
        {
            return Err(Error::new(
                13548,
                "Location13548",
                "sort spill exceeds BSON buffer limit",
            ));
        }
        if self.shared {
            let value = Value::array(vec![Value::array(record.key.clone()), record.row.clone()]);
            let bytes = crate::expression_value::storage::serialize(&value)?;
            self.file
                .write_all(&(bytes.len() as u64).to_le_bytes())
                .map_err(io)?;
            self.file.write_all(&bytes).map_err(io)?;
            self.count += 1;
            return Ok(());
        }
        for value in [
            Value::object(vec![("k".into(), Value::array(record.key.clone()))]),
            record.row.clone(),
        ] {
            let Bson::Document(document) = value.materialize(INTERNAL_BYTES)? else {
                unreachable!()
            };
            self.file
                .write_all(&crate::codec::encode(&document)?)
                .map_err(io)?;
        }
        self.count += 1;
        Ok(())
    }
    fn finish(self) -> Result<Run> {
        let mut file = self
            .file
            .into_inner()
            .map_err(|error| io(error.into_error()))?;
        file.rewind().map_err(io)?;
        Ok(Run {
            shared: self.shared,
            file: BufReader::new(file),
            remaining: self.count,
        })
    }
}
impl Run {
    fn document(&mut self) -> Result<Document> {
        let mut header = [0; 4];
        self.file.read_exact(&mut header).map_err(io)?;
        let length = i32::from_le_bytes(header);
        if length < 5 || length as usize > INTERNAL_BYTES {
            return Err(io("invalid run length"));
        }
        let mut bytes = vec![0; length as usize];
        bytes[..4].copy_from_slice(&header);
        self.file.read_exact(&mut bytes[4..]).map_err(io)?;
        crate::codec::decode(&bytes)
    }
    fn next(&mut self) -> Result<Option<Record>> {
        crate::session_cache::check_interrupt()?;
        if self.remaining == 0 {
            return Ok(None);
        }
        if self.shared {
            let mut length = [0; 8];
            self.file.read_exact(&mut length).map_err(io)?;
            let length = usize::try_from(u64::from_le_bytes(length)).map_err(io)?;
            let mut bytes = vec![0; length];
            self.file.read_exact(&mut bytes).map_err(io)?;
            let value = crate::expression_value::storage::decode(&bytes)?;
            let Data::Array(parts) = value.data() else {
                return Err(io("invalid shared record"));
            };
            let [keys, row] = parts.as_slice() else {
                return Err(io("invalid shared record arity"));
            };
            let Data::Array(key) = keys.data() else {
                return Err(io("invalid shared record keys"));
            };
            self.remaining -= 1;
            return Ok(Some(Record {
                key: key.clone(),
                row: row.clone(),
                bytes: 0,
            }));
        }
        let Some(Bson::Array(key)) = self.document()?.remove("k") else {
            return Err(io("invalid run key"));
        };
        let key = key
            .into_iter()
            .map(Value::from_bson)
            .collect::<Result<_>>()?;
        let row = Value::from_document(self.document()?)?;
        self.remaining -= 1;
        Ok(Some(Record { key, row, bytes: 0 }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::{doc, Regex};

    #[test]
    fn random_metadata_survives_resort_and_mixed_spill_runs() {
        let mut sort = Sorting::parse(
            &Bson::Document(doc! {
                "rank": {"$meta": "randVal"}, "_id": 1
            }),
            true,
        )
        .unwrap();
        sort.memory_limit = 350;
        let original = Value::from_document(doc! {"_id": 1, "randVal": "user"}).unwrap();
        for index in 0..16 {
            let row = original
                .clone()
                .with_rand_val((index >= 4).then_some(f64::from(index) / 16.0));
            sort.push(row).unwrap();
        }
        assert!(original.rand_val().is_none());
        sort.finish().unwrap();
        for index in (0..16).rev() {
            let row = sort.next().unwrap().unwrap();
            assert_eq!(
                row.rand_val(),
                (index >= 4).then_some(f64::from(index) / 16.0)
            );
            assert_eq!(
                row.materialize(1024).unwrap(),
                original.materialize(1024).unwrap()
            );
        }
        assert!(sort.next().unwrap().is_none());
    }

    #[test]
    fn text_score_survives_sort_spills() {
        let context = crate::expression::Context::default().with_text_score(true);
        let mut sort = Sorting::parse_stage(
            &Bson::Document(doc! {"score": {"$meta":"textScore"}, "_id":1}),
            true,
            Some(&context),
        )
        .unwrap();
        sort.memory_limit = 256;
        for id in 0..40 {
            let row = Value::from_document(doc! {"_id": id}).unwrap();
            sort.push(row.with_text_score(Some(f64::from(id / 2))))
                .unwrap();
        }
        assert!(sort.runs.iter().any(Option::is_some));
        sort.finish().unwrap();
        for id in (0..40).rev() {
            let row = sort.next().unwrap().unwrap();
            assert_eq!(row.text_score(), Some(f64::from(id / 2)));
            assert_eq!(row.get("_id").unwrap().scalar(), Some(&Bson::Int32(id ^ 1)));
        }
        assert!(sort.next().unwrap().is_none());
    }

    #[test]
    fn index_and_sort_metadata_survive_sort_spills() {
        let mut sort = Sorting::parse(&Bson::Document(doc! {"_id": -1}), true).unwrap();
        sort.memory_limit = 256;
        for id in 0..40 {
            let row = Value::from_document(doc! {"_id": id})
                .unwrap()
                .with_index_key(Value::from_document(doc! {"x": id*2}).unwrap())
                .with_sort_key(Value::array(vec![Value::int32(id)]));
            sort.push(row).unwrap();
        }
        assert!(sort.runs.iter().any(Option::is_some));
        sort.finish().unwrap();
        for id in (0..40).rev() {
            let row = sort.next().unwrap().unwrap();
            assert_eq!(
                row.index_key().unwrap().get("x").unwrap().scalar(),
                Some(&Bson::Int32(id * 2))
            );
            assert_eq!(
                row.sort_key().unwrap().materialize(1024).unwrap(),
                Bson::Array(vec![Bson::Int32(id)])
            );
        }
        assert!(sort.next().unwrap().is_none());
    }

    #[test]
    fn proximity_metadata_survives_sort_spills() {
        let mut sort = Sorting::parse(&Bson::Document(doc! {"_id": -1}), true).unwrap();
        sort.memory_limit = 256;
        for id in 0..40 {
            let row = Value::from_document(doc! {"_id": id}).unwrap();
            sort.push(row.with_proximity(f64::from(id), Value::int32(id)))
                .unwrap();
        }
        sort.finish().unwrap();
        for id in (0..40).rev() {
            let row = sort.next().unwrap().unwrap();
            let (distance, point) = row.proximity().unwrap();
            assert_eq!(*distance, f64::from(id));
            assert_eq!(point.materialize(1024).unwrap(), Bson::Int32(id));
        }
        assert!(sort.next().unwrap().is_none());
    }

    #[test]
    fn merging_bson_and_shared_runs_preserves_missing_array_positions() {
        let mut sort = Sorting::parse(&Bson::Document(doc! {"_id": -1}), true).unwrap();
        sort.memory_limit = 256;
        for index in 0..40 {
            let middle = if index % 2 == 0 {
                Value::null()
            } else {
                Value::missing()
            };
            sort.push(Value::object(vec![
                ("_id".into(), Value::int32(index)),
                (
                    "v".into(),
                    Value::array(vec![Value::int32(1), middle, Value::int32(3)]),
                ),
            ]))
            .unwrap();
        }
        assert!(sort.runs.iter().any(Option::is_some));
        sort.finish().unwrap();
        for index in (0..40).rev() {
            let row = sort.next().unwrap().unwrap();
            assert_eq!(row.get("_id").unwrap().scalar(), Some(&Bson::Int32(index)));
            let Data::Array(values) = row.get("v").unwrap().data() else {
                panic!("array")
            };
            assert_eq!(values.len(), 3);
            assert_eq!(values[1].is_missing(), index % 2 != 0);
        }
        assert!(sort.next().unwrap().is_none());
    }

    #[test]
    fn encoded_keys_keep_lexical_order_across_spill_runs() {
        let mut sort = Sorting::parse(&Bson::Document(doc! {"v": 1}), true).unwrap();
        sort.memory_limit = 256;
        sort.use_encoded_keys();
        let keys = [vec![2], vec![1, 2, 3], vec![1], vec![1, 2], vec![3, 0]];
        for (id, key) in keys.iter().enumerate() {
            sort.push_keyed(
                Value::from_document(doc! {"_id": id as i32}).unwrap(),
                vec![Value::from_bson(Bson::Binary(bson::Binary {
                    subtype: bson::spec::BinarySubtype::Generic,
                    bytes: key.clone(),
                }))
                .unwrap()],
            )
            .unwrap();
        }
        assert!(sort.runs.iter().any(Option::is_some));
        sort.finish().unwrap();
        let mut ids = Vec::new();
        while let Some(value) = sort.next().unwrap() {
            let Bson::Document(row) = value.materialize(INTERNAL_BYTES).unwrap() else {
                panic!("row")
            };
            ids.push(row.get_i32("_id").unwrap());
        }
        assert_eq!(ids, [2, 3, 1, 0, 4]);
    }

    #[test]
    fn external_runs_merge_top_keys_and_release_retained_rows() {
        let mut sort = Sorting::parse(&Bson::Document(doc! { "_id": -1 }), true).unwrap();
        sort.memory_limit = 2048;
        sort.top = Some(7);
        for index in 0..100 {
            sort.push(
                Value::from_document(doc! {
                    "_id": index,
                    "payload": "x".repeat(512),
                    "regex": Regex { pattern: "x".into(), options: "miim".into() },
                })
                .unwrap(),
            )
            .unwrap();
            assert!(sort.runs.len() < 10);
        }
        assert!(!sort.runs.is_empty());
        sort.finish().unwrap();
        for expected in (93..100).rev() {
            let row = sort.next().unwrap().unwrap();
            assert_eq!(
                row.get("_id").unwrap().scalar(),
                Some(&Bson::Int32(expected))
            );
            let Some(Bson::RegularExpression(regex)) = row.get("regex").unwrap().scalar() else {
                panic!()
            };
            assert_eq!(regex.options, "miim");
        }
        assert!(sort.next().unwrap().is_none());
        sort.clear();
        assert_eq!(sort.retained_bytes(), 0);
    }

    #[test]
    fn top_limit_prunes_before_memory_errors_and_shared_keys_keep_identity() {
        let payload = Value::from_bson(Bson::String("x".repeat(512))).unwrap();
        let make_row = |index| {
            Value::object(vec![
                ("_id".into(), Value::from_bson(Bson::Int32(index)).unwrap()),
                ("payload".into(), payload.clone()),
            ])
        };
        let mut bounded = Sorting::parse(&Bson::Document(doc! { "_id": 1 }), false).unwrap();
        bounded.memory_limit = 2048;
        bounded.top = Some(1);
        for index in (0..100).rev() {
            bounded.push(make_row(index)).unwrap();
            assert_eq!(bounded.rows.len(), 1);
        }
        bounded.finish().unwrap();
        let row = bounded.next().unwrap().unwrap();
        assert_eq!(row.get("payload").unwrap().identity(), payload.identity());
        assert_eq!(row.get("_id").unwrap().scalar(), Some(&Bson::Int32(0)));
        let mut unlimited = Sorting::parse(&Bson::Document(doc! { "_id": 1 }), false).unwrap();
        unlimited.memory_limit = 1;
        assert_eq!(unlimited.push(make_row(1)).unwrap_err().code, 292);
    }
}
