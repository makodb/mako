//! Assemble one physical bucket at a time. Schema compatibility and extrema
//! are per path, including array positions. The metadata value is shared by
//! every measurement and never appears in the data columns.
use super::{column, unpack::Rows, Series};
use crate::{
    codec,
    compare::{compare, rank},
    error::{Error, Result},
    MAX_BSON_BYTES,
};
use bson::{doc, oid::ObjectId, Bson, DateTime, Document};

pub(crate) const MAX_ROWS: usize = 1000;
const TARGET_BYTES: usize = 125 * 1024;
const MIN_ROWS: usize = 10;

pub(crate) enum Close {
    Count,
    Size,
    Schema,
}

fn canonical(value: &Bson) -> Bson {
    match value {
        Bson::Document(doc) => {
            let mut fields: Vec<_> = doc.iter().collect();
            fields.sort_unstable_by_key(|(k, _)| k.as_bytes());
            Bson::Document(
                fields
                    .into_iter()
                    .map(|(k, v)| (k.clone(), canonical(v)))
                    .collect(),
            )
        }
        Bson::Array(a) => Bson::Array(a.iter().map(canonical).collect()),
        _ => value.clone(),
    }
}

pub(crate) fn meta_key(meta: Option<&Bson>) -> Result<Vec<u8>> {
    match meta {
        None => Ok(Vec::new()),
        Some(v) => codec::encode(&doc! {"":v.clone()}),
    }
}

impl Series {
    pub(crate) fn millis(&self, row: &Document) -> Result<i64> {
        row.get_datetime(&self.time)
            .map(|dt| dt.timestamp_millis())
            .map_err(|_| {
                Error::bad_value(format!(
                    "'{}' must be present and contain a valid BSON UTC datetime value",
                    self.time
                ))
            })
    }
    pub(crate) fn span_ms(&self) -> i64 {
        i64::from(self.window.span()) * 1000
    }
    pub(crate) fn rounded(&self, millis: i64) -> i64 {
        let width = i64::from(self.window.rounding()) * 1000;
        millis.div_euclid(width).saturating_mul(width)
    }
}

pub(crate) struct Measurement {
    pub(crate) time: i64,
    pub(crate) meta: Option<Bson>,
    row: Document,
    bytes: usize,
}

impl Measurement {
    pub(crate) fn new(series: &Series, source: &Document) -> Result<Self> {
        let time = series.millis(source)?;
        crate::insert::validate_size_depth(source)?;
        let meta = series
            .meta
            .as_ref()
            .and_then(|m| source.get(m))
            .map(canonical);
        let mut row = Document::new();
        if let Some(id) = source.get("_id") {
            row.insert("_id", id.clone());
        }
        for (key, v) in source {
            if key != "_id" && !series.meta.as_ref().is_some_and(|m| key == m.as_str()) {
                row.insert(key.clone(), v.clone());
            }
        }
        let bytes = codec::encode(&row)?.len();
        Ok(Self {
            time,
            meta,
            row,
            bytes,
        })
    }
}

fn compatible(current: &Bson, next: &Bson) -> bool {
    match (current, next) {
        (Bson::Document(a), Bson::Document(b)) => same_schema(a, b),
        (Bson::Array(a), Bson::Array(b)) => a.iter().zip(b).all(|(x, y)| compatible(x, y)),
        _ => rank(current) == rank(next),
    }
}

fn same_schema(a: &Document, b: &Document) -> bool {
    b.iter()
        .all(|(name, new)| a.get(name).is_none_or(|old| compatible(old, new)))
}

fn merge_document(dest: &mut Document, row: &Document, min: bool) -> Result<()> {
    for (k, v) in row {
        match dest.get_mut(k) {
            Some(old) => merge(old, v, min)?,
            None => {
                dest.insert(k.clone(), v.clone());
            }
        }
    }
    Ok(())
}

fn merge(dest: &mut Bson, v: &Bson, min: bool) -> Result<()> {
    match (dest, v) {
        (Bson::Document(a), Bson::Document(b)) => merge_document(a, b, min)?,
        (Bson::Array(a), Bson::Array(b)) => {
            for (left, right) in a.iter_mut().zip(b) {
                merge(left, right, min)?;
            }
            if a.len() < b.len() {
                a.extend_from_slice(&b[a.len()..]);
            }
        }
        (old, new) => {
            let order = compare(new, old)?;
            if (min && order.is_lt()) || (!min && order.is_gt()) {
                *old = new.clone();
            }
        }
    }
    Ok(())
}

pub(crate) struct Open {
    pub(crate) start: i64,
    pub(crate) id: ObjectId,
    meta: Option<Bson>,
    min: Document,
    max: Document,
    rows: Vec<Document>,
    split: usize,
    sorted: bool,
    bytes: usize,
}

impl Open {
    pub(crate) fn empty(start: i64, meta: Option<Bson>, id: ObjectId) -> Self {
        Self {
            start,
            id,
            meta,
            min: Document::new(),
            max: Document::new(),
            rows: Vec::new(),
            split: 0,
            sorted: true,
            bytes: 0,
        }
    }

    pub(crate) fn reopen(series: &Series, mut doc: Document) -> Result<Option<Self>> {
        let invalid = || Error::bad_value("invalid time-series bucket control");
        let id = doc.get_object_id("_id").map_err(|_| invalid())?;
        let meta = doc.remove("meta");
        let control = doc.get_document("control").map_err(|_| invalid())?;
        let min = control.get_document("min").map_err(|_| invalid())?.clone();
        let max = control.get_document("max").map_err(|_| invalid())?.clone();
        let start = series.millis(&min)?;
        let sorted = control.get_i32("version") != Ok(3);
        let mut bytes = codec::encode(&min)?.len() + codec::encode(&max)?.len();
        let mut reader = Rows::new(doc, &series.time, None)?;
        let mut rows = Vec::new();
        while let Some(row) = reader.next()? {
            let time = series.millis(&row)?;
            // A direct bucket writer can supply incomplete extrema. Never
            // reconstruct a bucket in a way that would discard a column.
            if time < start
                || time > series.millis(&max)?
                || row
                    .keys()
                    .any(|k| !min.contains_key(k) || !max.contains_key(k))
            {
                return Ok(None);
            }
            bytes += codec::encode(&row)?.len();
            if rows.len() + 1 >= MAX_ROWS || bytes > MAX_BSON_BYTES {
                return Ok(None);
            }
            rows.push(row);
        }
        Ok(Some(Self {
            start,
            id,
            meta,
            min,
            max,
            split: rows.len(),
            rows,
            sorted,
            bytes,
        }))
    }

    pub(crate) fn close_reason(&self, next: &Measurement) -> Option<Close> {
        let bytes = self.bytes + next.bytes;
        if self.rows.len() >= MAX_ROWS {
            Some(Close::Count)
        } else if bytes > TARGET_BYTES && (self.rows.len() >= MIN_ROWS || bytes >= MAX_BSON_BYTES) {
            Some(Close::Size)
        } else if !same_schema(&self.min, &next.row) {
            Some(Close::Schema)
        } else {
            None
        }
    }

    pub(crate) fn crosses_target(&self, next: &Measurement) -> bool {
        !self.rows.is_empty()
            && self.bytes <= TARGET_BYTES
            && self.bytes + next.bytes > TARGET_BYTES
    }

    pub(crate) fn push(&mut self, series: &Series, next: Measurement) -> Result<()> {
        if self.rows.is_empty() {
            self.min = next.row.clone();
            self.min
                .insert(&series.time, DateTime::from_millis(self.start));
            self.max = next.row.clone();
            self.bytes += next.bytes * 2;
        } else {
            merge_document(&mut self.min, &next.row, true)?;
            merge_document(&mut self.max, &next.row, false)?;
        }
        self.bytes += next.bytes;
        self.rows.push(next.row);
        Ok(())
    }

    pub(crate) fn finish(mut self, series: &Series) -> Result<Document> {
        // New values are stably sorted together. Previously committed slots
        // retain their order. A late append changes version 2 to version 3.
        let time = |doc: &Document| {
            doc.get_datetime(&series.time)
                .expect("checked measurement time")
                .timestamp_millis()
        };
        self.rows[self.split..].sort_by_key(time);
        if self.split > 0 && self.split < self.rows.len() {
            self.sorted &= time(&self.rows[self.split - 1]) <= time(&self.rows[self.split]);
        }
        let count = self.rows.len();
        let mut data = Document::new();
        let mut values = Vec::with_capacity(count);
        for (i, name) in self.min.keys().enumerate() {
            if i.is_multiple_of(128) {
                crate::session_cache::check_interrupt()?;
            }
            values.clear();
            values.extend(self.rows.iter().map(|row| row.get(name)));
            data.insert(name.clone(), Bson::Binary(column::encode(&values)?));
        }
        let mut bucket = doc! {
            "_id":self.id,
            "control":{"version":if self.sorted {2}else{3},"min":self.min,"max":self.max,"count":count as i32},
        };
        if let Some(v) = self.meta {
            bucket.insert("meta", v);
        }
        bucket.insert("data", data);
        Ok(bucket)
    }
}
