//! Bucket catalog activity belongs to a collection incarnation in this
//! server process. A write builds a private copy and publishes it under
//! the storage gate only when the native transaction has committed.
use bson::{doc, Bson, Document};
use std::collections::HashMap;

type Generation = [u8; 12];

#[derive(Default)]
pub(super) struct Registry {
    databases: HashMap<String, HashMap<String, (Generation, Activity)>>,
}

impl Registry {
    pub(super) fn lookup(&self, db: &str, name: &str, generation: Generation) -> Option<Activity> {
        let (id, stats) = self.databases.get(db)?.get(name)?;
        (*id == generation).then_some(*stats)
    }

    pub(super) fn publish(
        &mut self,
        db: &str,
        name: &str,
        generation: Generation,
        stats: Activity,
    ) {
        let collections = self.databases.entry(db.to_owned()).or_default();
        collections.insert(name.to_owned(), (generation, stats));
    }

    pub(super) fn drop_collection(&mut self, db: &str, name: &str) {
        if let Some(collections) = self.databases.get_mut(db) {
            collections.remove(name);
            if collections.is_empty() {
                self.databases.remove(db);
            }
        }
    }

    pub(super) fn drop_database(&mut self, db: &str) {
        self.databases.remove(db);
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Activity {
    pub(super) active: i64,
    pub(super) inserts: i64,
    pub(super) updates: i64,
    pub(super) opened: i64,
    pub(super) count: i64,
    pub(super) schema: i64,
    pub(super) size: i64,
    pub(super) forward: i64,
    pub(super) committed: i64,
    pub(super) replaced: i64,
    pub(super) backwards: i64,
    pub(super) reopened: i64,
    pub(super) large: i64,
    pub(super) unsorted: i64,
    pub(super) fetched: i64,
    pub(super) queried: i64,
    pub(super) query_failed: i64,
    pub(super) reopen_failed: i64,
}

fn number(n: i64) -> Bson {
    i32::try_from(n).map(Bson::Int32).unwrap_or(Bson::Int64(n))
}

impl Activity {
    pub(super) fn closed(&mut self, reason: crate::timeseries::bucket::Close) {
        use crate::timeseries::bucket::Close;
        match reason {
            Close::Count => self.count += 1,
            Close::Size => self.size += 1,
            Close::Schema => self.schema += 1,
        }
    }

    pub(super) fn describe(self) -> Document {
        let commits = self.inserts + self.updates;
        doc! {
            "numActiveBuckets":number(self.active),
            "numBucketInserts":number(self.inserts),
            "numBucketUpdates":number(self.updates),
            "numBucketsOpenedDueToMetadata":number(self.opened),
            "numBucketsClosedDueToCount":number(self.count),
            "numBucketsClosedDueToSchemaChange":number(self.schema),
            "numBucketsClosedDueToSize":number(self.size),
            "numBucketsClosedDueToTimeForward":number(self.forward),
            "numBucketsClosedDueToMemoryThreshold":0,
            "numCommits":number(commits),
            "numMeasurementsGroupCommitted":0,
            "numWaits":0,
            "numMeasurementsCommitted":number(self.committed),
            "avgNumMeasurementsPerCommit":number(self.committed.checked_div(commits).unwrap_or(0)),
            "numBucketsClosedDueToReopening":number(self.replaced),
            "numBucketsArchivedDueToMemoryThreshold":0,
            "numBucketsArchivedDueToTimeBackward":number(self.backwards),
            "numBucketsReopened":number(self.reopened),
            "numBucketsKeptOpenDueToLargeMeasurements":number(self.large),
            "numBucketsClosedDueToCachePressure":0,
            "numBucketsFrozen":0,
            "numCompressedBucketsConvertedToUnsorted":number(self.unsorted),
            "numBucketsFetched":number(self.fetched),
            "numBucketsQueried":number(self.queried),
            "numBucketFetchesFailed":0,
            "numBucketQueriesFailed":number(self.query_failed),
            "numBucketReopeningsFailed":number(self.reopen_failed),
            "numDuplicateBucketsReopened":0,
            "numBucketDocumentsTooLargeInsert":0,
            "numBucketDocumentsTooLargeUpdate":0,
        }
    }
}
