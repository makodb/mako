//! Find sort keys and bounded external sorting. Temporary runs are anonymous
//! files; errors and cursor destruction release them through ordinary ownership.
use crate::compare::classic as compare;
use crate::error::{Error, Result};
use crate::expression::field_path;
use crate::key::{numeric_i32, numeric_integer};
use bson::{Bson, Document, FieldPath};
use std::cmp::Ordering;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, Write};

pub(crate) const MEMORY_LIMIT: usize = 100 * 1024 * 1024;
const NULL: Bson = Bson::Null;
const UNDEFINED: Bson = Bson::Undefined;
// A component containing NUL cannot be a BSON field. It reserves one
// position in a compound key without looking up a field in the document.
const DISTANCE: &str = "\0geoNearDistance";
const TEXT_SCORE: &str = "\0textScore";

pub(crate) fn illegal_point_sort() -> Error {
    Error::new(
        31138,
        "Location31138",
        "Illegal $meta sort: $meta: \"geoNearPoint\"",
    )
}

#[derive(Clone)]
pub(crate) struct Sort {
    pub(crate) fields: Vec<(Vec<bson::FieldName>, bool)>,
    /// A natural sort selects the collection scan direction instead of a sorter.
    pub natural_reverse: Option<bool>,
}

pub(crate) fn ascending(name: &bson::FieldName, direction: &Bson) -> Result<bool> {
    let Some(direction) = numeric_i32(direction)? else {
        let mut message = format!("Illegal key in $sort specification: {name}: ").into_bytes();
        crate::bson_diagnostic::value(&mut message, direction)?;
        return Err(Error::from_bytes(15974, "Location15974", message));
    };
    match direction {
        1 => Ok(true),
        -1 => Ok(false),
        _ => Err(Error::new(
            15975,
            "Location15975",
            "$sort key ordering must be 1 (for ascending) or -1 (for descending)",
        )),
    }
}

pub(crate) fn natural_direction(document: &Document) -> Result<Option<bool>> {
    let Some(value) = document.get("$natural") else {
        return Ok(None);
    };
    let direction = numeric_integer(value)?;
    if document.len() != 1 || !matches!(direction, Some(1 | -1)) {
        return Err(Error::bad_value(
            "$natural sort cannot be set to a value other than -1 or 1.",
        ));
    }
    Ok(Some(direction == Some(-1)))
}

#[derive(Clone, Copy)]
struct Part<'a> {
    value: &'a Bson,
    path: &'a [bson::FieldName],
    done: bool,
    indexed_array: bool,
}

impl Sort {
    pub fn explain_pattern(&self) -> Document {
        self.fields
            .iter()
            .enumerate()
            .map(|(i, (path, ascending))| {
                // Internal metadata slots are not BSON field names.
                if path == &[TEXT_SCORE] || path == &[DISTANCE] {
                    let name = if path == &[TEXT_SCORE] {
                        "textScore"
                    } else {
                        "geoNearDistance"
                    };
                    return (
                        format!("$computed{i}").into(),
                        Bson::Document(bson::doc! {"$meta":name}),
                    );
                }
                (
                    path.join_names("."),
                    Bson::Int32(if *ascending { 1 } else { -1 }),
                )
            })
            .collect()
    }

    pub fn parse(document: &Document) -> Result<Option<Self>> {
        let sort = Self::parse_find(document)?;
        if let Some(sort) = &sort {
            sort.validate_distance(false)?;
            sort.validate_text_score(false)?;
        }
        Ok(sort)
    }

    pub(crate) fn parse_find(document: &Document) -> Result<Option<Self>> {
        if document.is_empty() {
            return Ok(None);
        }
        if let Some(reverse) = natural_direction(document)? {
            return Ok(Some(Self {
                fields: Vec::new(),
                natural_reverse: Some(reverse),
            }));
        }
        let mut fields = Vec::new();
        for (name, direction) in document {
            if let Bson::Document(metadata) = direction {
                if metadata.get_str("$meta") == Ok("geoNearPoint") {
                    return Err(illegal_point_sort());
                }
                if let Ok(key @ ("geoNearDistance" | "textScore")) = metadata.get_str("$meta") {
                    if metadata.len() != 1 {
                        return Err(Error::new(
                            9,
                            "FailedToParse",
                            "Cannot have additional keys in a $meta sort specification",
                        ));
                    }
                    let name = if key == "textScore" {
                        TEXT_SCORE
                    } else {
                        DISTANCE
                    };
                    fields.push((vec![name.into()], false));
                    continue;
                }
                if let Some(meta) = metadata.get("$meta") {
                    let mut message = b"Illegal $meta sort: $meta: ".to_vec();
                    crate::bson_diagnostic::value(&mut message, meta)?;
                    return Err(Error::from_bytes(31138, "Location31138", message));
                }
                return Err(Error::unsupported("metadata sort is not implemented"));
            }
            let ascending = ascending(name, direction)?;
            let path = field_path(name)?;
            fields.push((path, ascending));
        }
        Ok(Some(Self {
            fields,
            natural_reverse: None,
        }))
    }

    fn distance_key(&self) -> bool {
        self.fields.iter().any(|(path, _)| path == &[DISTANCE])
    }

    pub(crate) fn has_text_score(&self) -> bool {
        self.fields.iter().any(|(path, _)| path == &[TEXT_SCORE])
    }

    pub(crate) fn validate_text_score(&self, available: bool) -> Result<()> {
        if !available && self.has_text_score() {
            return Err(Error::new(
                40218,
                "Location40218",
                "query requires text score metadata, but it is not available",
            ));
        }
        Ok(())
    }

    pub(crate) fn validate_distance(&self, proximity: bool) -> Result<()> {
        if !proximity && self.distance_key() {
            return Err(Error::new(
                40218,
                "Location40218",
                "query requires $geoNear distance metadata, but it is not available",
            ));
        }
        Ok(())
    }

    pub fn validate_collection(&self) -> Result<()> {
        if self.fields.len() > 32 {
            return Err(Error::new(13103, "Location13103", "too many compound keys"));
        }
        Ok(())
    }

    pub fn sorts_identifier(&self) -> bool {
        self.fields.len() == 1 && self.fields[0].0 == ["_id"]
    }

    pub(crate) fn key(&self, document: &Document) -> Result<Vec<Bson>> {
        // The reference's identifier-only index key generator preserves the
        // whole value. Pipeline transformations can produce array identifiers
        // even though stored documents cannot contain them.
        if self.sorts_identifier() {
            return Ok(vec![document.get("_id").unwrap_or(&NULL).clone()]);
        }
        self.key_with_positions(document, true, false)
    }

    pub(crate) fn metadata_key(
        &self,
        document: &Document,
        score: Option<f64>,
        query: &crate::query::Query,
    ) -> Result<crate::expression_value::Value> {
        let mut key = self.key(document)?;
        for ((path, _), item) in self.fields.iter().zip(&mut key) {
            if path == &[TEXT_SCORE] {
                *item = score.map_or(Bson::Null, Bson::Double);
            } else if path == &[DISTANCE] {
                if let Some((field, near)) = query.near() {
                    *item = near
                        .closest(document, field)?
                        .map_or(Bson::Null, |hit| Bson::Double(hit.distance));
                }
            } else if matches!(item, Bson::Undefined) {
                *item = Bson::Null;
            } else if !crate::collation::simple() {
                *item = crate::collation::comparison_value(item)?;
            }
        }
        crate::expression_value::Value::from_bson(Bson::Array(key))
    }

    pub(crate) fn ranked_key(&self, document: &Document, shared_prefix: bool) -> Result<Vec<Bson>> {
        self.key_with_positions(document, shared_prefix, shared_prefix)
    }

    fn key_with_positions(
        &self,
        document: &Document,
        numeric_positions: bool,
        check_indexed_arrays: bool,
    ) -> Result<Vec<Bson>> {
        let parts = self
            .fields
            .iter()
            .map(|(path, _)| Part {
                value: document.get(&path[0]).unwrap_or(&NULL),
                path: &path[1..],
                done: false,
                indexed_array: false,
            })
            .collect();
        let mut best = None;
        self.visit(parts, &mut best, numeric_positions, check_indexed_arrays)?;
        Ok(best.unwrap().into_iter().cloned().collect())
    }

    fn visit<'a>(
        &self,
        mut parts: Vec<Part<'a>>,
        best: &mut Option<Vec<&'a Bson>>,
        numeric_positions: bool,
        check_indexed_arrays: bool,
    ) -> Result<()> {
        let mut array: Option<&Vec<Bson>> = None;
        let mut expanding = false;
        for part in &mut parts {
            if part.done {
                if part.indexed_array {
                    let Bson::Array(values) = part.value else {
                        unreachable!()
                    };
                    if array.is_some_and(|previous| !std::ptr::eq(previous, values)) {
                        return Err(Error::bad_value(
                            "cannot sort with keys that are parallel arrays",
                        ));
                    }
                    array = Some(values);
                }
                continue;
            }
            while let Some((head, tail)) = part.path.split_first() {
                match part.value {
                    Bson::Array(_) => break,
                    Bson::Document(document) => {
                        part.value = document.get(head).unwrap_or(&NULL);
                        part.path = tail;
                    }
                    _ => {
                        part.value = &NULL;
                        part.path = &[];
                        break;
                    }
                }
            }
            if let Bson::Array(values) = part.value {
                if array.is_some_and(|previous| !std::ptr::eq(previous, values)) {
                    return Err(Error::bad_value(
                        "cannot sort with keys that are parallel arrays",
                    ));
                }
                array = Some(values);
                expanding = true;
            } else {
                part.done = true;
            }
        }
        if !expanding {
            let key: Vec<_> = parts.iter().map(|part| part.value).collect();
            let replace = match best.as_ref() {
                None => true,
                Some(previous) => self.compare_refs(&key, previous)? == Ordering::Less,
            };
            if replace {
                *best = Some(key);
            }
            return Ok(());
        }
        let array = array.unwrap();
        if array.is_empty() {
            for part in &mut parts {
                if !part.done {
                    part.value = if part.path.is_empty() {
                        &UNDEFINED
                    } else {
                        &NULL
                    };
                    part.done = true;
                }
            }
            return self.visit(parts, best, numeric_positions, check_indexed_arrays);
        }
        for part in &parts {
            if numeric_positions && !part.done {
                checked_array_position(part.path, array)?;
            }
        }
        let positions_only = numeric_positions
            && parts
                .iter()
                .all(|part| part.done || array_position(part.path, array).is_some());
        for value in array
            .iter()
            .take(if positions_only { 1 } else { array.len() })
        {
            let mut candidate = parts.clone();
            for part in &mut candidate {
                if !part.done {
                    if let Some(index) =
                        array_position(part.path, array).filter(|_| numeric_positions)
                    {
                        part.value = &array[index];
                        part.path = &part.path[1..];
                        part.done = part.path.is_empty();
                        // The full ranked key generator retains an indexed
                        // terminal array as a value, while still rejecting two
                        // independent arrays in the same compound key.
                        part.indexed_array = check_indexed_arrays
                            && part.done
                            && matches!(part.value, Bson::Array(_));
                    } else {
                        part.value = value;
                        if part.path.is_empty() {
                            // Only the first array level at a terminal path expands.
                            part.done = true;
                        } else if !matches!(value, Bson::Document(_)) {
                            part.value = &NULL;
                            part.done = true;
                        }
                    }
                }
            }
            self.visit(candidate, best, numeric_positions, check_indexed_arrays)?;
        }
        Ok(())
    }

    fn compare_refs(&self, left: &[&Bson], right: &[&Bson]) -> Result<Ordering> {
        for ((left, right), (_, ascending)) in left.iter().zip(right).zip(&self.fields) {
            let order = compare(left, right)?;
            if order != Ordering::Equal {
                return Ok(if *ascending { order } else { order.reverse() });
            }
        }
        Ok(Ordering::Equal)
    }

    fn compare(&self, left: &Record, right: &Record) -> Result<Ordering> {
        crate::session_cache::check_interrupt()?;
        for ((left, right), (_, ascending)) in left.key.iter().zip(&right.key).zip(&self.fields) {
            let order = compare(left, right)?;
            if order != Ordering::Equal {
                return Ok(if *ascending { order } else { order.reverse() });
            }
        }
        Ok(Ordering::Equal)
    }
}

pub(crate) fn array_offset(component: &[u8]) -> Option<usize> {
    match component {
        b"0" => Some(0),
        [b'1'..=b'9', ..] => std::str::from_utf8(component).ok()?.parse().ok(),
        _ => None,
    }
}

fn array_position(path: &[bson::FieldName], array: &[Bson]) -> Option<usize> {
    array_offset(path.first()?.as_bytes()).filter(|index| *index < array.len())
}

/// A numeric component selects a position only when that position exists.
/// An object field of the same name on any member makes the prefix ambiguous.
pub(crate) fn checked_array_position(
    path: &[bson::FieldName],
    array: &[Bson],
) -> Result<Option<usize>> {
    let position = array_position(path, array);
    if position.is_some()
        && array.iter().any(|value| {
            value
                .as_document()
                .is_some_and(|document| document.contains_key(&path[0]))
        })
    {
        let mut message = b"Ambiguous field name found in array (do not use numeric field names in embedded elements in an array), field: '".to_vec();
        message.extend_from_slice(path[0].as_bytes());
        message.extend_from_slice(b"' for array: ");
        crate::bson_diagnostic::array_object(&mut message, array)?;
        return Err(Error::from_bytes(16746, "Location16746", message));
    }
    Ok(position)
}

struct Record {
    key: Vec<Bson>,
    index: Option<Box<[u8]>>,
    // Sequence addresses start at one. Zero means no metadata requested.
    record_id: i64,
    document: Box<[u8]>,
    bytes: usize,
}

impl Record {
    fn new(
        sort: &Sort,
        document: Document,
        projection: &crate::projection::Projection,
    ) -> Result<Self> {
        let key = sort.key(&document)?;
        let document = if sort
            .fields
            .iter()
            .all(|(path, _)| projection.preserves_sort_path(path))
        {
            projection.prune_for_sort(document)
        } else {
            document
        };
        Self::keyed(key, document)
    }

    fn keyed(key: Vec<Bson>, document: Document) -> Result<Self> {
        // The BSON encoder grows geometrically. Compact the retained buffer
        // so spare capacity cannot make a valid sort exceed its memory budget.
        let document = crate::codec::encode(&document)?.into_boxed_slice();
        let bytes = document.len()
            + key.capacity() * std::mem::size_of::<Bson>()
            + key.iter().map(heap_size).sum::<usize>()
            + std::mem::size_of::<Self>();
        Ok(Self {
            key,
            record_id: 0,
            index: None,
            document,
            bytes,
        })
    }
}

fn heap_size(value: &Bson) -> usize {
    match value {
        Bson::String(value) | Bson::Symbol(value) | Bson::JavaScriptCode(value) => value.capacity(),
        Bson::RawString(value) => value.capacity(),
        Bson::Array(values) => {
            values.capacity() * std::mem::size_of::<Bson>()
                + values.iter().map(heap_size).sum::<usize>()
        }
        Bson::Document(value) => value
            .iter()
            .map(|(key, value)| key.capacity() + heap_size(value) + 128)
            .sum(),
        Bson::Binary(value) => value.bytes.capacity(),
        // DbPointer keeps its namespace private in the BSON crate. Its wire
        // size provides a conservative payload estimate without cloning it.
        Bson::DbPointer(_) => crate::expression::value_size(value).unwrap_or(crate::MAX_BSON_BYTES),
        Bson::RegularExpression(value) => value.pattern.capacity() + value.options.capacity(),
        Bson::JavaScriptCodeWithScope(value) => {
            value.code.capacity()
                + value
                    .scope
                    .iter()
                    .map(|(key, value)| key.capacity() + heap_size(value) + 128)
                    .sum::<usize>()
        }
        _ => 0,
    }
}

// The GEO_NEAR stage buffers rows in a min-heap and compares distance
// alone. In particular, equal distances do not acquire an _id tie-breaker.
struct ByDistance(Record);

impl ByDistance {
    fn distance(&self) -> f64 {
        self.0.key[0].as_f64().expect("proximity key")
    }

    fn release(self, dest: &mut Vec<Record>) {
        // A location first found outside its own interval cannot be
        // returned by a later scan (notably legacy non-wrapping 2d keys).
        if self.distance() >= self.0.key[1].as_f64().expect("search lower bound") {
            dest.push(self.0);
        }
    }
}

impl Ord for ByDistance {
    fn cmp(&self, other: &Self) -> Ordering {
        other.distance().total_cmp(&self.distance())
    }
}

impl PartialOrd for ByDistance {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Eq for ByDistance {}
impl PartialEq for ByDistance {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

pub(crate) struct Sorter {
    pub projection_before_sort: bool,
    distance: bool,
    sort: Sort,
    records: Vec<Record>,
    bytes: usize,
    runs: Vec<Option<Run>>,
    allow_disk: bool,
    top: Option<usize>,
    memory_limit: usize,
}

impl Sorter {
    pub fn new(sort: Sort, allow_disk: bool, top: Option<usize>) -> Self {
        Self {
            projection_before_sort: false,
            distance: false,
            sort,
            records: Vec::new(),
            bytes: 0,
            runs: Vec::new(),
            allow_disk,
            top,
            memory_limit: if allow_disk {
                32 * 1024 * 1024
            } else {
                MEMORY_LIMIT
            },
        }
    }

    pub fn push(
        &mut self,
        document: Document,
        projection: &crate::projection::Projection,
    ) -> Result<()> {
        self.push_record_id(document, projection, None)
    }

    pub(crate) fn push_record_id(
        &mut self,
        document: Document,
        projection: &crate::projection::Projection,
        id: Option<i64>,
    ) -> Result<()> {
        let mut record = Record::new(&self.sort, document, projection)?;
        // A trial sort may defer projection to its winning candidate.
        record.record_id = id.unwrap_or_default();
        self.push_record(record)
    }

    pub(crate) fn distances(allow_disk: bool, top: Option<usize>) -> Self {
        // Keep the distance in the sort record, outside the user document.
        let sort = Sort {
            fields: vec![(Vec::new(), true)],
            natural_reverse: None,
        };
        Self {
            distance: true,
            ..Self::new(sort, allow_disk, top)
        }
    }

    /// Index metadata belongs to the selected entry. Reconstructing it
    /// after sorting could choose another element of a multikey array.
    pub(crate) fn push_indexed(
        &mut self,
        document: Document,
        index: Document,
        id: Option<i64>,
        projection: &crate::projection::Projection,
    ) -> Result<()> {
        let key = self.sort.key(&document)?;
        let mut record = Record::keyed(
            key,
            if projection.key_without_document() {
                Document::new()
            } else {
                document
            },
        )?;
        let bytes = crate::codec::encode(&index)?.into_boxed_slice();
        record.bytes += bytes.len();
        record.index = Some(bytes);
        record.record_id = id.unwrap_or_default();
        self.push_record(record)
    }

    pub(crate) fn push_text(&mut self, document: Document, score: Option<f64>) -> Result<()> {
        self.push_text_record(document, score, None)
    }

    pub(crate) fn push_text_record(
        &mut self,
        document: Document,
        score: Option<f64>,
        id: Option<i64>,
    ) -> Result<()> {
        let mut key = self.sort.key(&document)?;
        for ((path, _), item) in self.sort.fields.iter().zip(&mut key) {
            if path == &[TEXT_SCORE] {
                *item = score.map_or(Bson::Null, Bson::Double);
            }
        }
        let mut record = Record::keyed(key, document)?;
        record.record_id = id.unwrap_or_default();
        self.push_record(record)
    }

    pub(crate) fn push_proximity(
        &mut self,
        document: Document,
        query: &crate::query::Query,
    ) -> Result<()> {
        let mut key = self.sort.key(&document)?;
        if self.sort.distance_key() {
            let (field, request) = query.near().expect("proximity sort");
            let distance = request
                .closest(&document, field)?
                .map_or(Bson::Null, |hit| Bson::Double(hit.distance));
            for ((path, _), item) in self.sort.fields.iter().zip(&mut key) {
                if path == &[DISTANCE] {
                    *item = distance.clone();
                }
            }
        }
        self.push_record(Record::keyed(key, document)?)
    }

    pub(crate) fn push_distance(&mut self, doc: Document, distance: f64, lower: f64) -> Result<()> {
        self.push_record(Record::keyed(
            vec![Bson::Double(distance), Bson::Double(lower)],
            doc,
        )?)
    }

    /// Estimate the next search radius using the rows released in this
    /// ring, including hits buffered by an earlier covering. The heuristic
    /// needs only the 300 and 600 thresholds. Never reopen a spill run.
    pub(crate) fn interval_population(&self, lower: f64, upper: f64) -> Result<usize> {
        if self.records.len() < 300 {
            return Ok(0);
        }
        let mut count = 0;
        for record in self.records.iter().rev() {
            crate::session_cache::check_interrupt()?;
            let d = record.key[0].as_f64().unwrap();
            if d >= lower && d < upper && d >= record.key[1].as_f64().unwrap() {
                count += 1;
                if count > 600 {
                    break;
                }
            }
        }
        Ok(count)
    }

    pub(crate) fn enough_within(&self, radius: f64) -> bool {
        self.top.is_some_and(|limit| {
            self.records.len() >= limit
                && self
                    .records
                    .iter()
                    .filter(|record| {
                        let d = record.key[0].as_f64().unwrap();
                        d < radius && d >= record.key[1].as_f64().unwrap()
                    })
                    .take(limit)
                    .count()
                    == limit
        })
    }

    // A limit above a proximity FETCH counts only rows accepted by its
    // residual. Keep all scanned records for the execution statistics.
    // Expressions must be evaluated just once in final distance order.
    pub(crate) fn enough_matching(
        &self,
        radius: f64,
        limit: usize,
        filter: &crate::query::Query,
    ) -> Result<bool> {
        if filter.uses_expression() || self.records.len() < limit {
            return Ok(false);
        }
        let mut count = 0;
        for record in &self.records {
            crate::session_cache::check_interrupt()?;
            let distance = record.key[0].as_f64().unwrap();
            if distance < radius
                && distance >= record.key[1].as_f64().unwrap()
                && filter.matches(&crate::codec::decode(&record.document)?)?
            {
                count += 1;
                if count == limit {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn push_record(&mut self, record: Record) -> Result<()> {
        self.bytes += record.bytes;
        if self.distance {
            self.records.push(record);
        } else if let Some(removed) =
            crate::selection_order::retain_top(&mut self.records, record, self.top, &|a, b| {
                self.sort.compare(a, b)
            })?
        {
            self.bytes -= removed.bytes;
        }
        if self.bytes > self.memory_limit {
            self.order()?;
            if self.bytes > self.memory_limit {
                if !self.allow_disk {
                    return Err(Error::new(
                        292,
                        "QueryExceededMemoryLimitNoDiskUseAllowed",
                        "sort exceeded its memory limit without disk use",
                    ));
                }
                self.spill()?;
            }
        }
        Ok(())
    }

    fn order(&mut self) -> Result<()> {
        if self.distance {
            let mut heap = std::collections::BinaryHeap::<ByDistance>::new();
            let mut previous = None;
            for record in std::mem::take(&mut self.records) {
                crate::session_cache::check_interrupt()?;
                let lower = record.key[1].as_f64().unwrap();
                // Finish a complete search interval before draining it.
                if previous != Some(lower) {
                    while heap.peek().is_some_and(|row| row.distance() < lower) {
                        heap.pop().unwrap().release(&mut self.records);
                    }
                    previous = Some(lower);
                }
                heap.push(ByDistance(record));
            }
            while let Some(row) = heap.pop() {
                crate::session_cache::check_interrupt()?;
                row.release(&mut self.records);
            }
        } else {
            crate::selection_order::order_top(&mut self.records, self.top, &|a, b| {
                self.sort.compare(a, b)
            })?;
        }
        if let Some(top) = self.top {
            if self.records.len() > top {
                self.records.truncate(top);
                self.records.shrink_to_fit();
            }
        }
        self.bytes = self.records.iter().map(|record| record.bytes).sum();
        Ok(())
    }

    fn spill(&mut self) -> Result<()> {
        let mut writer = RunWriter::new()?;
        for record in self.records.drain(..) {
            writer.push(&record)?;
        }
        self.records = Vec::new();
        self.bytes = 0;
        let mut run = writer.finish()?;
        if run.bytes != 0 {
            crate::explain::sort_spilled(run.bytes);
        }
        // Binary carry merging bounds open files to logarithmic in row count.
        let mut level = 0;
        loop {
            if level == self.runs.len() {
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
        let mut writer = RunWriter::new()?;
        let mut a = left.next()?;
        let mut b = right.next()?;
        while a.is_some() || b.is_some() {
            if self.top.is_some_and(|top| writer.count >= top) {
                break;
            }
            let from_left = match (&a, &b) {
                (Some(a), Some(b)) => self.sort.compare(a, b)? != Ordering::Greater,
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

    pub fn finish(mut self) -> Result<Sorted> {
        self.order()?;
        if self.runs.is_empty() {
            let documents: VecDeque<_> = self
                .records
                .into_iter()
                .map(|record| (record.document, record.index, record.record_id))
                .collect();
            return Ok(Sorted {
                source: Source::Memory(documents),
                pending: None,
            });
        }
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
        Ok(Sorted {
            source: Source::Disk(result.unwrap()),
            pending: None,
        })
    }
}

struct RunWriter {
    writer: BufWriter<File>,
    count: usize,
    bytes: i64,
}
struct Run {
    reader: BufReader<File>,
    remaining: usize,
    bytes: i64,
}

impl RunWriter {
    fn new() -> Result<Self> {
        Ok(Self {
            writer: BufWriter::new(tempfile::tempfile().map_err(io_error)?),
            count: 0,
            bytes: 0,
        })
    }
    fn push(&mut self, record: &Record) -> Result<()> {
        crate::session_cache::check_interrupt()?;
        // Serialize borrowed values to avoid another copy of a large sort key.
        let encoded = crate::codec::encode_array("k", &record.key)?;
        self.writer
            .write_all(&record.record_id.to_le_bytes())
            .map_err(io_error)?;
        self.writer
            .write_all(&[u8::from(record.index.is_some())])
            .map_err(io_error)?;
        if let Some(index) = &record.index {
            self.writer.write_all(index).map_err(io_error)?;
            self.bytes += index.len() as i64;
        }
        self.writer.write_all(&encoded).map_err(io_error)?;
        self.writer.write_all(&record.document).map_err(io_error)?;
        self.count += 1;
        self.bytes += (9 + encoded.len() + record.document.len()) as i64;
        Ok(())
    }
    fn finish(self) -> Result<Run> {
        let mut file = self
            .writer
            .into_inner()
            .map_err(|error| io_error(error.into_error()))?;
        file.rewind().map_err(io_error)?;
        Ok(Run {
            reader: BufReader::new(file),
            remaining: self.count,
            bytes: self.bytes,
        })
    }
}

impl Run {
    fn next(&mut self) -> Result<Option<Record>> {
        crate::session_cache::check_interrupt()?;
        if self.remaining == 0 {
            return Ok(None);
        }
        let mut id = [0u8; 8];
        self.reader.read_exact(&mut id).map_err(io_error)?;
        let mut present = [0u8; 1];
        self.reader.read_exact(&mut present).map_err(io_error)?;
        let index = match present[0] {
            0 => None,
            1 => Some(
                read_bson(&mut self.reader, crate::expression::MAX_RESULT_BYTES)?
                    .into_boxed_slice(),
            ),
            _ => {
                return Err(Error::new(
                    1,
                    "InternalError",
                    "invalid sort run index metadata",
                ))
            }
        };
        let encoded_key = read_bson(&mut self.reader, 32 * crate::MAX_BSON_BYTES + 1024)?;
        let mut key = crate::codec::decode(&encoded_key)?;
        drop(encoded_key);
        let Some(Bson::Array(key)) = key.remove("k") else {
            return Err(Error::new(1, "InternalError", "invalid sort run key"));
        };
        let document =
            read_bson(&mut self.reader, crate::expression::MAX_RESULT_BYTES)?.into_boxed_slice();
        self.remaining -= 1;
        Ok(Some(Record {
            key,
            record_id: i64::from_le_bytes(id),
            index,
            document,
            bytes: 0,
        }))
    }
}

fn read_bson(reader: &mut impl Read, maximum: usize) -> Result<Vec<u8>> {
    let mut header = [0; 4];
    reader.read_exact(&mut header).map_err(io_error)?;
    let length = i32::from_le_bytes(header);
    if length < 5 || length as usize > maximum {
        return Err(Error::new(1, "InternalError", "invalid sort run length"));
    }
    let mut bytes = vec![0; length as usize];
    bytes[..4].copy_from_slice(&header);
    reader.read_exact(&mut bytes[4..]).map_err(io_error)?;
    Ok(bytes)
}

pub(crate) struct Sorted {
    source: Source,
    pending: Option<Document>,
}
type RetainedRow = (Box<[u8]>, Option<Box<[u8]>>, i64);
enum Source {
    Memory(VecDeque<RetainedRow>),
    Disk(Run),
}

impl Sorted {
    pub(crate) fn next(&mut self) -> Result<Option<Document>> {
        Ok(self.next_record()?.map(|(doc, _, _)| doc))
    }

    pub(crate) fn next_record(&mut self) -> Result<Option<crate::secondary_scan::Fetched>> {
        crate::session_cache::check_interrupt()?;
        let encoded = match &mut self.source {
            Source::Memory(documents) => documents.pop_front(),
            Source::Disk(run) => run
                .next()?
                .map(|record| (record.document, record.index, record.record_id)),
        };
        encoded
            .map(|(bytes, index, id)| {
                Ok((
                    crate::codec::decode(&bytes)?,
                    index.as_deref().map(crate::codec::decode).transpose()?,
                    (id != 0).then_some(id),
                ))
            })
            .transpose()
    }
    pub(crate) fn has_more(&self) -> bool {
        self.pending.is_some()
            || match &self.source {
                Source::Memory(documents) => !documents.is_empty(),
                Source::Disk(run) => run.remaining != 0,
            }
    }
    #[cfg(test)]
    pub fn page(
        &mut self,
        size: usize,
        skip: &mut usize,
        projection: &crate::projection::Projection,
        query: &crate::query::Query,
    ) -> Result<(Vec<Document>, bool)> {
        self.page_filtered(
            size,
            skip,
            projection,
            query,
            false,
            crate::cursor_batch::Budget::find(false),
        )
    }

    pub fn page_filtered(
        &mut self,
        size: usize,
        skip: &mut usize,
        projection: &crate::projection::Projection,
        query: &crate::query::Query,
        filter: bool,
        mut budget: crate::cursor_batch::Budget,
    ) -> Result<(Vec<Document>, bool)> {
        let mut batch = Vec::new();
        while batch.len() < size {
            let document = match self.pending.take() {
                Some(document) => document,
                None => {
                    let Some((document, index, id)) = self.next_record()? else {
                        break;
                    };
                    if filter && !query.matches(&document)? {
                        continue;
                    }
                    crate::explain::advanced(crate::explain::Advanced::Sort);
                    if *skip != 0 {
                        *skip -= 1;
                        continue;
                    }
                    crate::explain::advanced(crate::explain::Advanced::Select);
                    let document = projection.apply_indexed(document, query, id, index)?;
                    crate::explain::advanced(crate::explain::Advanced::Project);
                    document
                }
            };
            let length = crate::codec::encode(&document).map_err(bson_error)?.len();
            if !budget.accepts(length) {
                self.pending = Some(document);
                break;
            }
            budget.push(length);
            batch.push(document);
        }
        // A full batch stops execution before asking the sorter for EOF.
        // The command layer handles the plan's explicit limit behavior.
        let more = batch.len() == size || self.has_more();
        Ok((batch, more))
    }
}

fn bson_error(error: impl std::fmt::Display) -> Error {
    Error::new(1, "InternalError", error.to_string())
}
fn io_error(error: std::io::Error) -> Error {
    Error::new(1, "InternalError", format!("sort temporary file: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::doc;

    #[test]
    fn proximity_merges_spilled_runs_with_bounds_and_limit() {
        for top in [None, Some(11)] {
            let mut sorter = Sorter::distances(true, top);
            sorter.memory_limit = 900;
            for id in (0..64).rev() {
                sorter
                    .push_distance(doc! {"_id":id,"payload":"x".repeat(256)}, f64::from(id), 0.)
                    .unwrap();
            }
            // A second location from an already returned document must
            // neither take a slot in the limit nor leak from a merged run.
            sorter.push_distance(doc! {"_id":-1}, 0.5, 1.).unwrap();
            let mut sorted = sorter.finish().unwrap();
            assert!(matches!(sorted.source, Source::Disk(_)));
            for id in 0..top.unwrap_or(64) {
                let row = sorted.next().unwrap().unwrap();
                assert_eq!(row.get_i32("_id"), Ok(id as i32));
                assert_eq!(row.len(), 2);
            }
            assert!(sorted.next().unwrap().is_none());
        }
        let mut blocked = Sorter::distances(false, None);
        blocked.memory_limit = 10;
        assert_eq!(
            blocked
                .push_distance(doc! {"x":0}, 5., 0.)
                .unwrap_err()
                .code,
            292
        );
    }

    #[test]
    fn record_addresses_follow_rows_through_spilled_top_k_and_full_sorts() {
        let projection = crate::projection::Projection::parse(&doc! {}).unwrap();
        for top in [None, Some(13)] {
            let pattern = Sort::parse(&doc! {"rank":1}).unwrap().unwrap();
            let mut sorter = Sorter::new(pattern, true, top);
            sorter.memory_limit = 700;
            for i in 0..80_i32 {
                sorter
                    .push_record_id(
                        doc! {"_id":i,"rank":79-i,"$recordId":"original","other":"x".repeat(128)},
                        &projection,
                        Some(100 + i64::from(i)),
                    )
                    .unwrap();
            }
            let mut rows = sorter.finish().unwrap();
            assert!(matches!(rows.source, Source::Disk(_)));
            for i in (0..80_i32).rev().take(top.unwrap_or(80)) {
                let (row, _, id) = rows.next_record().unwrap().unwrap();
                assert_eq!(row.get_i32("_id"), Ok(i));
                assert_eq!(row.get_str("$recordId"), Ok("original"));
                assert_eq!(id, Some(100 + i64::from(i)));
            }
            assert!(rows.next_record().unwrap().is_none());
        }
    }

    #[test]
    fn secondary_metadata_follows_the_original_key_through_spill() {
        let sort = Sort::parse(&doc! {"rank":1}).unwrap().unwrap();
        let mut projection = crate::projection::Projection::parse(&doc! {
            "_id":1,"i":{"$meta":"indexKey"},"s":{"$meta":"sortKey"}
        })
        .unwrap();
        projection.prepare_metadata(Some(&sort)).unwrap();
        let mut sorter = Sorter::new(sort, true, None);
        sorter.memory_limit = 256;
        for i in 0..31_i32 {
            sorter
                .push_indexed(
                    doc! {"_id":i,"a":[-1,i],"rank":30-i},
                    doc! {"a":i},
                    None,
                    &projection,
                )
                .unwrap();
        }
        let mut rows = sorter.finish().unwrap();
        assert!(matches!(rows.source, Source::Disk(_)));
        let query = crate::query::Query::parse(&doc! {}).unwrap();
        for i in (0..31_i32).rev() {
            let (batch, _) = rows.page(1, &mut 0, &projection, &query).unwrap();
            assert_eq!(batch, vec![doc! {"_id":i,"i":{"a":i},"s":[30-i]}]);
        }
        assert!(!rows.has_more());
    }

    #[test]
    fn retained_bson_buffers_fit_the_sort_budget() {
        let sort = Sort::parse(&doc! {"rank": 1}).unwrap().unwrap();
        let projection = crate::projection::Projection::parse(&doc! {}).unwrap();
        let query = crate::query::Query::parse(&doc! {}).unwrap();
        let mut sorter = Sorter::new(sort, false, None);
        sorter.memory_limit = 100 * 1024;
        for id in 0..10 {
            sorter
                .push(
                    doc! {"_id": id, "rank": 10-id, "payload": "x".repeat(9 * 1024)},
                    &projection,
                )
                .unwrap();
        }
        let mut sorted = sorter.finish().unwrap();
        assert!(matches!(sorted.source, Source::Memory(_)));
        for id in (0..10).rev() {
            let (batch, _) = sorted.page(1, &mut 0, &projection, &query).unwrap();
            assert_eq!(batch[0].get_i32("_id").unwrap(), id);
            assert_eq!(batch[0].get_str("payload").unwrap().len(), 9 * 1024);
        }
        assert!(!sorted.has_more());
    }

    #[test]
    fn multikey_correlation_and_parallel_arrays() {
        let sort = Sort::parse(&doc! {"a.x":1,"a.y":-1}).unwrap().unwrap();
        assert_eq!(
            sort.key(&doc! {"a":[{"x":1,"y":8},{"x":2,"y":10}]})
                .unwrap(),
            vec![Bson::Int32(1), Bson::Int32(8)]
        );
        assert_eq!(
            sort.key(&doc! {"a":[{"x":[1],"y":[2]}]}).unwrap_err().code,
            2
        );
    }

    #[test]
    fn positional_projection_after_sort_spill_and_skip() {
        for memory_limit in [1, usize::MAX] {
            let execution = crate::explain::Execution::new();
            let sort = Sort::parse(&doc! { "_id": -1 }).unwrap().unwrap();
            let projection = crate::projection::Projection::parse(&doc! { "a.$": 1 }).unwrap();
            let mut query = crate::query::Query::parse(&doc! { "needle": 2 }).unwrap();
            query.normalize();
            let mut sorter = Sorter::new(sort, true, None);
            sorter.memory_limit = memory_limit;
            for id in 0..6 {
                let mut needle = vec![0; 3];
                needle[id as usize % 3] = 2;
                sorter
                    .push(
                        doc! { "_id": id, "a": [10, 20, 30], "needle": needle },
                        &projection,
                    )
                    .unwrap();
            }
            let mut sorted = sorter.finish().unwrap();
            let mut skip = 1;
            let mut actual = Vec::new();
            loop {
                let (batch, more) = sorted.page(2, &mut skip, &projection, &query).unwrap();
                actual.extend(batch);
                if !more {
                    break;
                }
            }
            assert_eq!(
                actual,
                (0..5)
                    .rev()
                    .map(|id| doc! { "_id": id, "a": [(id % 3 + 1) * 10] })
                    .collect::<Vec<_>>()
            );
            let counters = execution.counters();
            assert_eq!(counters.sorted, 6);
            assert_eq!(counters.selected, 5);
            assert_eq!(counters.projected, 5);
            assert_eq!(counters.sort_spills > 0, memory_limit == 1);
            assert_eq!(counters.sort_spilled_bytes > 0, memory_limit == 1);
        }
    }

    #[test]
    fn spilled_regex_keys_and_rows_preserve_option_order() {
        let sort = Sort::parse(&doc! { "v": 1 }).unwrap().unwrap();
        let projection = crate::projection::Projection::parse(&doc! {}).unwrap();
        let mut sorter = Sorter::new(sort, true, None);
        sorter.memory_limit = 1;
        for options in ["mi", "im", "ii", "miim", "i"] {
            sorter
                .push(
                    doc! { "_id": options, "v": Bson::RegularExpression(bson::Regex {
                        pattern: "a".into(), options: options.into()
                    }) },
                    &projection,
                )
                .unwrap();
        }
        let mut sorted = sorter.finish().unwrap();
        let mut actual = Vec::new();
        loop {
            let (batch, more) = sorted
                .page(
                    2,
                    &mut 0,
                    &projection,
                    &crate::query::Query::parse(&doc! {}).unwrap(),
                )
                .unwrap();
            for row in batch {
                let Bson::RegularExpression(regex) = &row["v"] else {
                    panic!("lost regex type");
                };
                assert_eq!(row.get_str("_id").unwrap(), regex.options);
                actual.push(regex.options.clone());
            }
            if !more {
                break;
            }
        }
        assert_eq!(actual, ["i", "ii", "im", "mi", "miim"]);
    }

    #[test]
    fn merge_runs_top_k_and_memory_limit() {
        for allow_disk in [false, true] {
            for top in [None, Some(3)] {
                let sort = Sort::parse(&doc! {"v":1,"_id":-1}).unwrap().unwrap();
                let mut sorter = Sorter::new(sort, allow_disk, top);
                sorter.memory_limit = 2048;
                let mut expected = Vec::new();
                let mut failure = false;
                for id in (0..103).rev() {
                    let document = doc! {"_id":id,"v":id%7};
                    expected.push(document.clone());
                    if let Err(error) = sorter.push(
                        document,
                        &crate::projection::Projection::parse(&doc! {}).unwrap(),
                    ) {
                        assert!(!allow_disk && top.is_none());
                        assert_eq!(error.code, 292);
                        failure = true;
                        break;
                    }
                }
                if failure {
                    continue;
                }
                expected.sort_by_key(|document| {
                    (
                        document.get_i32("v").unwrap(),
                        -document.get_i32("_id").unwrap(),
                    )
                });
                if let Some(top) = top {
                    expected.truncate(top);
                }
                let mut sorted = sorter.finish().unwrap();
                let projection = crate::projection::Projection::parse(&doc! {"_id":1}).unwrap();
                let mut skip = 1;
                let mut actual = Vec::new();
                loop {
                    let (batch, more) = sorted
                        .page(
                            2,
                            &mut skip,
                            &projection,
                            &crate::query::Query::parse(&doc! {}).unwrap(),
                        )
                        .unwrap();
                    actual.extend(batch);
                    if !more {
                        break;
                    }
                }
                assert_eq!(
                    actual,
                    expected
                        .into_iter()
                        .skip(1)
                        .map(|row| doc! {"_id":row.get_i32("_id").unwrap()})
                        .collect::<Vec<_>>()
                );
            }
        }
    }
}
