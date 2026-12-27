//! Logical time travels with commands. Only committing a storage transaction
//! changes the applied watermark used for causal reads.
use super::*;

impl Node {
    pub(crate) fn observe_time(&self, cmd: &Document, authenticated: bool) -> Result<()> {
        let Ok(metadata) = cmd.get_document("$clusterTime") else {
            return Ok(());
        };
        crate::request_metadata::cluster_time(
            &crate::request_fields::Fields::borrowed(metadata),
            "request.$clusterTime",
        )?;
        if let Some(Bson::Binary(hash)) = metadata
            .get_document("signature")
            .ok()
            .and_then(|s| s.get("hash"))
        {
            if hash.bytes.len() != 20 {
                return Err(Error::new(
                    12,
                    "UnsupportedFormat",
                    format!("Unsupported SHA1Block hash length: {}", hash.bytes.len()),
                ));
            }
        }
        let stamp = metadata
            .get_timestamp("clusterTime")
            .map_err(|_| Error::bad_value("missing cluster time"))?;
        let wall = DateTime::now().timestamp_millis() / 1000;
        if i64::from(stamp.time).saturating_sub(wall) > self.limits.clock_drift() {
            return Err(Error::new(
                205,
                "ClusterTimeFailsRateLimiter",
                format!(
                    "New $clusterTime, {}, is too far from this node's wall clock time, {wall}.",
                    stamp.time
                ),
            ));
        }
        if stamp.time > i32::MAX as u32 || stamp.increment > i32::MAX as u32 {
            return Err(Error::new(
                40484,
                "Location40484",
                "$clusterTime cannot be advanced beyond its maximum value",
            ));
        }
        // The development replica profile has no cluster signing keys.
        // Unsigned client metadata cannot advance an authenticated server.
        if !authenticated {
            self.clock.observe(stamp);
        }
        Ok(())
    }

    pub(super) fn logical_time(&self) -> Timestamp {
        let at = self.last();
        self.clock.current().map_or(at, |logical| logical.max(at))
    }
}

#[derive(Default)]
pub(crate) struct Periodic {
    idle: Option<(Timestamp, Instant)>,
}

impl Periodic {
    pub(crate) fn tick(
        &mut self,
        node: &Node,
        store: &Store,
        worker: &mut Worker,
        now: Instant,
    ) -> Result<()> {
        let Some(interval) = node
            .limits
            .noop_interval()
            .filter(|_| node.writable_primary())
        else {
            self.idle = None;
            return Ok(());
        };
        let applied = node.last();
        let Some((_, since)) = self.idle.filter(|(at, _)| *at == applied) else {
            self.idle = Some((applied, now));
            return Ok(());
        };
        if now.duration_since(since) < interval {
            return Ok(());
        }
        self.idle = Some((applied, now));
        // Check again under the write gate in case a user write won the race.
        let _term = Scope::enter(node);
        store.transaction(worker, |tx| {
            if node.writable_primary()
                && node.last() == applied
                && node.limits.noop_interval().is_some()
            {
                tx.oplog_note(&doc! {"msg":"periodic noop"});
            }
            Ok(())
        })?;
        self.idle = Some((node.last(), now));
        Ok(())
    }
}
