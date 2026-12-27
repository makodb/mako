//! Pre-image counters belong to this member and live for one process.
//! Scan state travels with a target when the monitor yields between batches.
use super::*;

impl DocumentTransaction<'_> {
    pub(crate) fn image_lifetime(&mut self) -> Result<Option<i64>> {
        let parameter = self.get(
            "config",
            "clusterParameters",
            &Bson::String("changeStreamOptions".into()),
        )?;
        Ok(parameter
            .as_ref()
            .and_then(|p| p.get_document("preAndPostImages").ok())
            .and_then(|images| images.get("expireAfterSeconds"))
            .map(crate::key::numeric_i64)
            .transpose()?
            .flatten()
            .filter(|s| *s > 0))
    }
}

#[derive(Default, Clone)]
pub(super) struct Scan {
    previous: Option<[u8; 16]>,
    started: Option<Instant>,
    bytes: i64,
    internal: i64,
    max_start: i64,
}

impl Scan {
    pub(super) fn begin(&mut self) {
        *self = Self {
            previous: self.previous,
            started: Some(Instant::now()),
            ..Default::default()
        };
    }

    pub(super) fn eligible(&mut self, row: &Document, bytes: usize, cutoff: i64) -> bool {
        let Ok(wall) = row.get_datetime("operationTime") else {
            return false;
        };
        // Clustered image keys are ordered by source UUID, timestamp
        // and ordinal. Only the first row of each source counts here.
        if let Some(Bson::Binary(uuid)) =
            row.get_document("_id").ok().and_then(|id| id.get("nsUUID"))
        {
            if let Ok(value) = <[u8; 16]>::try_from(uuid.bytes.as_slice()) {
                if self.previous != Some(value) {
                    self.previous = Some(value);
                    self.internal += 1;
                    self.max_start = self.max_start.max(wall.timestamp_millis());
                }
            }
        }
        let expired = wall.timestamp_millis() <= cutoff;
        if expired {
            self.bytes += bytes as i64;
        }
        expired
    }
}

#[derive(Default)]
struct Totals {
    passes: i64,
    deleted: i64,
    bytes: i64,
    internal: i64,
    max_start: i64,
    elapsed: Duration,
}

#[derive(Default)]
pub(crate) struct ImageMetrics(Mutex<Totals>);

impl ImageMetrics {
    pub(super) fn committed(&self, scan: &mut Scan, deleted: usize, exhausted: bool) {
        let Some(started) = scan.started.take() else {
            return;
        };
        let mut totals = self.0.lock().unwrap_or_else(|e| e.into_inner());
        totals.passes += i64::from(exhausted);
        totals.deleted += deleted as i64;
        totals.bytes = totals.bytes.saturating_add(scan.bytes);
        totals.internal += scan.internal;
        totals.max_start = totals.max_start.max(scan.max_start);
        totals.elapsed += started.elapsed();
    }

    pub(crate) fn snapshot(&self, seconds: Option<i64>) -> Document {
        let s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut result = doc! {"purgingJob": {
            "totalPass": s.passes,
            "docsDeleted": s.deleted,
            "bytesDeleted": s.bytes,
            "scannedCollections": s.passes,
            "scannedInternalCollections": s.internal,
            "maxStartWallTimeMillis": s.max_start,
            "timeElapsedMillis": s.elapsed.as_millis().min(i64::MAX as u128) as i64
        }};
        if let Some(seconds) = seconds {
            result.insert("expireAfterSeconds", seconds);
        }
        result
    }
}
