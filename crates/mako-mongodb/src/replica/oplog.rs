//! Operation log limits and truncation statistics for a single member.
//! The catalog bounds persist. The retention floor is a live process setting.
use super::*;
use crate::ddl_request::{missing, unknown, wrong_types};
use crate::request_fields::Fields;
use std::collections::HashSet;
use std::sync::atomic::AtomicI64;

const MIB: i64 = 1024 * 1024;
const MIN_MB: i64 = 990;
pub(crate) const MAX_MB: i64 = crate::capped::MAX_SIZE / MIB;

#[derive(Default, Clone, Copy)]
pub(crate) struct Options {
    pub(crate) size_mb: Option<i64>,
    pub(crate) hours: Option<f64>,
}

pub(crate) struct State {
    pub(crate) initial_bytes: i64,
    hours: AtomicU64,
    truncations: AtomicI64,
    micros: AtomicI64,
}

impl State {
    pub(super) fn new(store: &Store, options: Options) -> Self {
        let initial_bytes = options.size_mb.map(|mb| mb * MIB).unwrap_or_else(|| {
            let free = store.oplog_disk_space();
            (free / 20).clamp((MIN_MB * MIB) as u64, (50 * 1024 * MIB) as u64) as i64
        });
        Self {
            initial_bytes,
            hours: AtomicU64::new(options.hours.unwrap_or_default().to_bits()),
            truncations: AtomicI64::new(0),
            micros: AtomicI64::new(0),
        }
    }

    pub(crate) fn hours(&self) -> f64 {
        f64::from_bits(self.hours.load(Ordering::Acquire))
    }

    pub(crate) fn statistics(&self) -> Document {
        let mut info = doc! {
            "totalTimeProcessingMicros":0_i64,"processingMethod":"scanning",
            "truncateMarkersCount":0_i64
        };
        let hours = self.hours();
        if hours > 0.0 {
            info.insert("oplogMinRetentionHours", hours);
        }
        info.insert(
            "totalTimeTruncatingMicros",
            self.micros.load(Ordering::Relaxed),
        );
        info.insert("truncateCount", self.truncations.load(Ordering::Relaxed));
        info
    }
}

#[derive(Default)]
pub(crate) struct Pending {
    pub(crate) retain_for_hours: f64,
    pub(crate) hours: Option<f64>,
    pub(crate) truncations: i64,
    pub(crate) micros: i64,
}

impl Pending {
    // Publish only after the write succeeds, still under the commit gate.
    pub(crate) fn commit(self, state: &State) {
        if let Some(hours) = self.hours {
            state.hours.store(hours.to_bits(), Ordering::Release);
        }
        if self.truncations > 0 {
            state.micros.fetch_add(self.micros, Ordering::Relaxed);
            state
                .truncations
                .fetch_add(self.truncations, Ordering::Relaxed);
        }
    }
}

const COMMAND: &str = "replSetResizeOplog";

fn number(name: &str, value: &Bson) -> Result<f64> {
    crate::arithmetic::as_double(value).ok_or_else(|| {
        wrong_types(
            &format!("{COMMAND}.{name}"),
            value,
            "long, decimal, double, int",
        )
    })
}

pub(crate) fn resize(store: &Store, worker: &mut Worker, fields: &Fields<'_>) -> Result<Document> {
    let mut seen = HashSet::new();
    let mut size = None;
    let mut hours = None;
    for field in fields.0.iter().skip(1) {
        let key = match field.name.as_str() {
            Some(key @ ("size" | "minRetentionHours")) => key,
            Some(key) if crate::request_metadata::FIELDS.contains(&key) => continue,
            _ => return Err(unknown(COMMAND, &field.name)),
        };
        if field.is_null() {
            continue;
        }
        let value = number(key, &field.value)?;
        let minimum = if key == "size" { MIN_MB } else { 0 };
        if value.is_nan() || value < minimum as f64 {
            let actual = crate::bson_diagnostic::stream_double(value);
            return Err(Error::bad_value(format!(
                "BSON field '{key}' value must be >= {minimum}, actual value '{actual}'"
            )));
        }
        if !value.is_finite() || (key == "size" && value > MAX_MB as f64) {
            return Err(Error::bad_value(format!(
                "BSON field '{key}' value is out of range"
            )));
        }
        field.check_duplicate(&mut seen, COMMAND)?;
        if key == "size" {
            size = Some((value * MIB as f64) as i64);
        } else {
            hours = Some(value);
        }
    }
    let first = &fields.0[0];
    if first.is_null() {
        return Err(missing("replSetResizeOplog.replSetResizeOplog"));
    }
    number(COMMAND, &first.value)?;
    store.transaction(worker, |tx| tx.resize_oplog(size, hours))?;
    Ok(doc! {"ok":1.0})
}
