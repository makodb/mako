//! Persistent collection identity, independent of its current namespace.
use crate::error::{Error, Result};
use bson::{doc, oid::ObjectId, spec::BinarySubtype, Binary, Bson, Document, Uuid};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};

/// BSON field order in $listCatalog reflects the last catalog operation.
/// A new clustered collection initially has no secondary identifier map.
#[derive(Clone, Copy, Default)]
pub(crate) enum CatalogOrder {
    Initial,
    #[default]
    Updated,
    Renamed,
    RenamedWithoutIndexes,
}

pub(crate) struct Collection {
    pub order: CatalogOrder,
    pub id: [u8; 12],
    // Version 5 stores ordinary rows in insertion order. Older catalogs
    // keep their original _id layout through option and index rewrites.
    pub(super) sequence_keys: bool,
    // A bucket whose rounded start lies outside the signed 32-bit
    // seconds interval disables ObjectId pruning for this generation.
    pub(super) extended_range: bool,
    // Legacy catalogs kept the _id tree under the record namespace. A
    // rebuild publishes a new tree without moving or rewriting records.
    pub identifier: [u8; 12],
    pub identifier_version: i32,
    pub generation: [u8; 12],
    pub database_epoch: [u8; 12],
    pub uuid: Uuid,
    pub indexes: Vec<Index>,
    pub options: Document,
}

/// Each secondary index owns a storage identity independent of its name. Build
/// progress is committed with key batches so reopening can resume safely.
pub(crate) struct Index {
    pub id: [u8; 12],
    pub spec: Document,
    pub information: Option<Document>,
    pub build: Option<IndexBuild>,
}

pub(crate) struct IndexBuild {
    pub uuid: Uuid,
    pub after: Option<Vec<u8>>,
    /// Shared by every pending index of a replica-set build. Legacy
    /// and local build records have no quorum.
    pub quorum: Option<Bson>,
}

impl Index {
    pub fn information(&self) -> Document {
        self.information
            .clone()
            .unwrap_or_else(|| crate::index_spec::information(&self.spec))
    }

    fn encode(&self) -> Document {
        let mut value = doc! {"id": ObjectId::from_bytes(self.id), "spec": &self.spec};
        if let Some(information) = &self.information {
            value.insert("information", information.clone());
        }
        if let Some(build) = &self.build {
            let mut progress = doc! {"uuid": build.uuid};
            if let Some(quorum) = &build.quorum {
                progress.insert("quorum", quorum.clone());
            }
            if let Some(after) = &build.after {
                progress.insert(
                    "after",
                    Binary {
                        subtype: BinarySubtype::Generic,
                        bytes: after.clone(),
                    },
                );
            }
            value.insert("build", progress);
        }
        value
    }

    fn decode(value: &Document) -> Option<Self> {
        let id = value.get_object_id("id").ok()?.bytes();
        let spec = crate::index_spec::normalize(value.get_document("spec").ok()?).ok()?;
        if spec.get_str("name").ok()? == "_id_" {
            return None;
        }
        let build = match value.get("build") {
            None => None,
            Some(Bson::Document(progress)) => {
                let uuid = bson::from_bson(progress.get("uuid")?.clone()).ok()?;
                let after = match progress.get("after") {
                    None => None,
                    Some(Bson::Binary(value)) if value.subtype == BinarySubtype::Generic => {
                        Some(value.bytes.clone())
                    }
                    _ => return None,
                };
                let quorum = match progress.get("quorum") {
                    None => None,
                    Some(value @ Bson::Int32(0..=50)) => Some(value.clone()),
                    Some(value @ Bson::String(name)) if !name.is_empty() => Some(value.clone()),
                    _ => return None,
                };
                Some(IndexBuild {
                    uuid,
                    after,
                    quorum,
                })
            }
            _ => return None,
        };
        let information = match value.get("information") {
            None => None,
            Some(Bson::Document(information)) => {
                let normalized = crate::index_spec::normalize(information).ok()?;
                let mut information = information.clone();
                // A numeric option ignored by this index type can be NaN.
                // IEEE comparisons reject even a byte-identical stored value.
                if normalized != spec
                    && crate::codec::encode(&normalized).ok()?
                        != crate::codec::encode(&spec).ok()?
                {
                    // The first ordered-information format left this field stale
                    // when session maintenance repaired a custom TTL duration.
                    // Recover that exact case from the authoritative specification;
                    // other catalog disagreements remain invalid.
                    if spec.get_str("name").ok()? != "lsidTTLIndex"
                        || spec.get_document("key").ok()? != &doc! {"lastUse": 1}
                    {
                        return None;
                    }
                    information.insert(
                        "expireAfterSeconds",
                        spec.get_i32("expireAfterSeconds").ok()?,
                    );
                    if crate::index_spec::normalize(&information).ok()? != spec {
                        return None;
                    }
                }
                Some(information)
            }
            _ => return None,
        };
        Some(Self {
            id,
            spec,
            build,
            information,
        })
    }
}

/// An immutable result cursor owns an anonymous file. Retaining a snapshot costs bounded
/// memory, and closing or expiring the cursor also releases its disk space.
pub(crate) struct Snapshot {
    reader: BufReader<File>,
    remaining: usize,
    first: bool,
    limit: usize,
}

pub(crate) struct SnapshotWriter {
    writer: BufWriter<File>,
    count: usize,
    bulk_write: bool,
    bytes: usize,
}

impl SnapshotWriter {
    pub fn new() -> Result<Self> {
        Ok(Self {
            writer: BufWriter::new(tempfile::tempfile().map_err(snapshot_io)?),
            count: 0,
            bulk_write: false,
            bytes: 0,
        })
    }

    pub fn bulk_write() -> Result<Self> {
        let mut writer = Self::new()?;
        writer.bulk_write = true;
        Ok(writer)
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn push(&mut self, document: &Document) -> Result<()> {
        let bytes = crate::codec::encode(document)
            .map_err(|error| Error::new(1, "InternalError", error.to_string()))?;
        let limit = crate::MAX_BSON_BYTES + if self.bulk_write { 16 * 1024 } else { 0 };
        if bytes.len() > limit {
            if self.bulk_write {
                let size = bytes.len();
                let ok = document.get_f64("ok").unwrap_or(0.0);
                return Err(Error::new(10334, "BSONObjectTooLarge", format!("BSONObj size: {size} (0x{size:X}) is invalid. Size must be between 0 and {limit}(16MB) First element: ok: {ok:.1}")));
            }
            return Err(Error::new(
                10334,
                "BSONObjectTooLarge",
                "catalog entry exceeds 16 MiB",
            ));
        }
        self.writer.write_all(&bytes).map_err(snapshot_io)?;
        self.count += 1;
        self.bytes += bytes.len();
        Ok(())
    }

    pub fn finish(self) -> Result<Snapshot> {
        let mut file = self
            .writer
            .into_inner()
            .map_err(|error| snapshot_io(error.into_error()))?;
        file.rewind().map_err(snapshot_io)?;
        Ok(Snapshot {
            reader: BufReader::new(file),
            remaining: self.count,
            first: true,
            limit: crate::MAX_BSON_BYTES + if self.bulk_write { 16 * 1024 } else { 0 },
        })
    }
}

impl Snapshot {
    pub(crate) fn is_empty(&self) -> bool {
        self.remaining == 0
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn send_output(self) -> Result<(File, usize)> {
        if !self.first || self.limit != crate::MAX_BSON_BYTES {
            return Err(Error::new(
                1,
                "InternalError",
                "expected a new output snapshot",
            ));
        }
        Ok((self.reader.into_inner(), self.remaining))
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn receive_output(mut file: File, count: usize) -> Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let metadata = file.metadata().map_err(snapshot_io)?;
        if !metadata.is_file() || metadata.nlink() != 0 || count as u64 > metadata.len() / 5 {
            return Err(Error::new(1, "InternalError", "invalid output snapshot"));
        }
        file.rewind().map_err(snapshot_io)?;
        Ok(Self {
            reader: BufReader::new(file),
            remaining: count,
            first: true,
            limit: crate::MAX_BSON_BYTES,
        })
    }

    #[cfg(test)]
    pub fn retained_bytes(&self) -> usize {
        self.reader.capacity()
    }

    pub fn page(&mut self, batch_size: usize) -> Result<(Vec<Document>, bool)> {
        let mut batch = Vec::new();
        let first = std::mem::replace(&mut self.first, false);
        let mut budget = crate::cursor_batch::Budget::catalog(first);
        while batch.len() < batch_size && self.remaining != 0 {
            let mut header = [0; 4];
            self.reader.read_exact(&mut header).map_err(snapshot_io)?;
            let length = i32::from_le_bytes(header);
            if !(5..=self.limit as i32).contains(&length) {
                return Err(Error::new(
                    1,
                    "InternalError",
                    "invalid catalog snapshot length",
                ));
            }
            let length = length as usize;
            if !budget.accepts(length) {
                self.reader
                    .seek(SeekFrom::Current(-4))
                    .map_err(snapshot_io)?;
                break;
            }
            let mut encoded = vec![0; length];
            encoded[..4].copy_from_slice(&header);
            self.reader
                .read_exact(&mut encoded[4..])
                .map_err(snapshot_io)?;
            batch.push(
                crate::codec::decode(&encoded)
                    .map_err(|error| Error::new(1, "InternalError", error.to_string()))?,
            );
            self.remaining -= 1;
            budget.push(length);
        }
        Ok((batch, self.remaining != 0))
    }
}

fn snapshot_io(error: std::io::Error) -> Error {
    Error::new(1, "InternalError", format!("catalog snapshot I/O: {error}"))
}

impl Collection {
    pub fn new() -> Self {
        let id = ObjectId::new().bytes();
        Self {
            id,
            order: CatalogOrder::default(),
            sequence_keys: true,
            extended_range: false,
            identifier: id,
            identifier_version: 2,
            generation: ObjectId::new().bytes(),
            database_epoch: [0; 12],
            uuid: Uuid::new(),
            indexes: Vec::new(),
            options: Document::new(),
        }
    }

    pub fn decode(value: &[u8]) -> Result<Self> {
        if let Ok(id) = <[u8; 12]>::try_from(value) {
            // The first storage format used the data identifier as its entire
            // catalog value. Derive a stable UUID until that row is rewritten.
            let mut uuid = [0; 16];
            uuid.copy_from_slice(&Sha256::digest(id)[..16]);
            uuid[6] = (uuid[6] & 15) | 0x40;
            uuid[8] = (uuid[8] & 63) | 0x80;
            return Ok(Self {
                id,
                order: CatalogOrder::default(),
                sequence_keys: false,
                extended_range: false,
                identifier: id,
                identifier_version: 2,
                generation: id,
                database_epoch: [0; 12],
                uuid: Uuid::from_bytes(uuid),
                indexes: Vec::new(),
                options: Document::new(),
            });
        }
        let invalid = || Error::new(1, "InternalError", "invalid collection catalog record");
        let document = crate::codec::decode(value).map_err(|_| invalid())?;
        let version = document.get_i32("version").map_err(|_| invalid())?;
        if !matches!(version, 1..=6) {
            return Err(invalid());
        }
        let id = document.get_object_id("id").map_err(|_| invalid())?.bytes();
        let identifier = match (version, document.get("identifier")) {
            (5 | 6, Some(Bson::ObjectId(key))) => key.bytes(),
            (4, Some(Bson::ObjectId(key))) if key.bytes() != id => key.bytes(),
            (1..=3, None) => id,
            _ => return Err(invalid()),
        };
        let generation = document
            .get_object_id("generation")
            .map_err(|_| invalid())?
            .bytes();
        let uuid = bson::from_bson(document.get("uuid").ok_or_else(invalid)?.clone())
            .map_err(|_| invalid())?;
        let database_epoch = match document.get("databaseEpoch") {
            None => [0; 12],
            Some(bson::Bson::ObjectId(value)) => value.bytes(),
            _ => return Err(invalid()),
        };
        let indexes = if version == 1 {
            if document.contains_key("indexes") {
                return Err(invalid());
            }
            Vec::new()
        } else {
            let values = document.get_array("indexes").map_err(|_| invalid())?;
            if values.len() > if version == 6 { 64 } else { 63 } {
                return Err(invalid());
            }
            let mut indexes = Vec::<Index>::new();
            for value in values {
                let index =
                    Index::decode(value.as_document().ok_or_else(invalid)?).ok_or_else(invalid)?;
                if index.id == id
                    || index.id == identifier
                    || indexes.iter().any(|other| {
                        other.id == index.id || other.spec.get("name") == index.spec.get("name")
                    })
                {
                    return Err(invalid());
                }
                indexes.push(index);
            }
            indexes
        };
        let options = if version >= 3 {
            let information = document.get_document("options").map_err(|_| invalid())?;
            let mut parsed = crate::collection_validation_options::Options::default();
            if let Some(value) = information.get("timeseries") {
                if version != 6 {
                    return Err(invalid());
                }
                let series = crate::timeseries::Series::parse(value).map_err(|_| invalid())?;
                // $out accepts field combinations that create rejects. A
                // persisted paired view still needs a single-path metaField.
                if series.meta.as_ref().is_some_and(|name| name.contains('.')) {
                    return Err(invalid());
                }
                parsed.series = Some(series);
            }
            for (field, value) in information {
                if parsed.series.is_some() && field == "timeseries" {
                    continue;
                }
                if let Some(name @ ("storageEngine" | "indexOptionDefaults")) = field.as_str() {
                    crate::storage_options::collection(
                        name,
                        value,
                        &mut parsed.storage,
                        parsed.series.is_some(),
                    )
                    .map_err(|_| invalid())?;
                    continue;
                }
                if field == "temp"
                    && value.as_bool() == Some(true)
                    && information.get_bool("capped") == Ok(true)
                {
                    continue;
                }
                if !parsed
                    .field(field, value, "create")
                    .map_err(|_| invalid())?
                {
                    return Err(invalid());
                }
            }
            parsed.capped.validate().map_err(|_| invalid())?;
            if (version == 6) != parsed.clustered.index.is_some()
                || parsed.clustered.expiration_requested()
                    && (version != 6
                        || !matches!(information.get_i64("expireAfterSeconds"), Ok(0..)))
            {
                return Err(invalid());
            }
            let mut expected = parsed.information(None);
            if information.get_bool("temp") == Ok(true) {
                expected.insert("temp", true);
            }
            let oplog = matches!(document.get("oplog"), Some(Bson::Boolean(true)))
                && version == 5
                && parsed.capped.enabled == Some(true)
                && indexes.is_empty()
                && information.len() == 3;
            if (parsed.capped.auto_index == Some(false)) != oplog || expected != *information {
                return Err(invalid());
            }
            information.clone()
        } else {
            if document.contains_key("options") {
                return Err(invalid());
            }
            Document::new()
        };
        // Only an explicit create.idIndex can select v1. It cannot carry
        // a collation and older collection formats always used v2 here.
        let identifier_version = match document.get("identifierVersion") {
            None => 2,
            Some(Bson::Int32(1)) if version == 5 && !options.contains_key("collation") => 1,
            _ => return Err(invalid()),
        };
        let order = match document.get("catalogOrder") {
            None => CatalogOrder::Updated,
            Some(Bson::Int32(1)) if version == 6 && indexes.is_empty() => CatalogOrder::Initial,
            Some(Bson::Int32(2)) => CatalogOrder::Renamed,
            Some(Bson::Int32(3)) if version == 6 && indexes.is_empty() => {
                CatalogOrder::RenamedWithoutIndexes
            }
            _ => return Err(invalid()),
        };
        // Catalogs predating this field may contain pre-epoch buckets.
        // Retain the conservative scan until the series is replaced.
        let extended_range = match document.get("usesExtendedRange") {
            Some(Bson::Boolean(value)) if options.contains_key("timeseries") => *value,
            None => options.contains_key("timeseries"),
            _ => return Err(invalid()),
        };
        Ok(Self {
            options,
            order,
            identifier_version,
            sequence_keys: version == 5,
            extended_range,
            id,
            identifier,
            generation,
            database_epoch,
            uuid,
            indexes,
        })
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        let version = if self.clustered() {
            6
        } else if self.sequence_keys {
            5
        } else if self.identifier != self.id {
            4
        } else if !self.options.is_empty() {
            3
        } else if !self.indexes.is_empty() {
            2
        } else {
            1
        };
        let mut value = doc! { "version": version, "id": ObjectId::from_bytes(self.id),
        "generation": ObjectId::from_bytes(self.generation), "uuid": self.uuid,
        "databaseEpoch": ObjectId::from_bytes(self.database_epoch) };
        if version >= 4 {
            value.insert("identifier", ObjectId::from_bytes(self.identifier));
        }
        match self.order {
            CatalogOrder::Updated => (),
            CatalogOrder::Initial => {
                value.insert("catalogOrder", 1);
            }
            CatalogOrder::Renamed => {
                value.insert("catalogOrder", 2);
            }
            CatalogOrder::RenamedWithoutIndexes => {
                value.insert("catalogOrder", 3);
            }
        }
        if self.identifier_version != 2 {
            value.insert("identifierVersion", self.identifier_version);
        }
        if version >= 3 {
            value.insert("options", self.options.clone());
        }
        if self.options.get_bool("autoIndexId") == Ok(false) {
            value.insert("oplog", true);
        }
        if self.options.contains_key("timeseries") {
            value.insert("usesExtendedRange", self.extended_range);
        }
        if version >= 2 {
            value.insert(
                "indexes",
                self.indexes.iter().map(Index::encode).collect::<Vec<_>>(),
            );
        }
        crate::codec::encode(&value)
            .map_err(|error| Error::new(1, "InternalError", error.to_string()))
    }

    pub fn creation_conflict(&self, database: &str, collection: &str) -> Result<()> {
        let mut existing = doc! {"uuid": self.uuid};
        existing.extend(self.options.clone());
        let mut message = format!(
            "namespace {database}.{collection} already exists, but with different options: "
        )
        .into_bytes();
        crate::bson_diagnostic::document(&mut message, &existing)?;
        Err(Error::from_bytes(48, "NamespaceExists", message))
    }

    pub fn capped(&self) -> bool {
        self.options.get_bool("capped") == Ok(true)
    }

    pub(crate) fn idless(&self, name: &str) -> bool {
        name == crate::profiler::COLLECTION
            || (matches!(name, crate::replica::OPLOG | "system.healthlog")
                && self.capped()
                && self.options.get_bool("autoIndexId") == Ok(false))
    }

    pub(crate) fn clustered(&self) -> bool {
        self.options.contains_key("clusteredIndex")
    }

    pub fn sequenced(&self) -> bool {
        self.sequence_keys || self.capped() && !self.clustered()
    }

    pub fn information(&self, name: &str) -> Document {
        let mut info = doc! { "name": name, "type": "collection", "options": &self.options,
        "info": { "readOnly": false, "uuid": self.uuid }};
        if self.options.contains_key("timeseries") || name == "system.preimages" && self.clustered()
        {
            info.get_document_mut("options")
                .expect("collection options")
                .insert("clusteredIndex", true);
        }
        if !self.idless(name) && !self.clustered() {
            info.insert("idIndex", self.identifier_spec());
        }
        info
    }

    pub fn index_count(&self, name: &str) -> usize {
        self.indexes.len() + usize::from(!self.idless(name) && !self.clustered())
    }

    pub fn identifier_index_spec() -> Document {
        doc! { "v": 2, "key": { "_id": 1 }, "name": "_id_" }
    }

    pub(crate) fn collation(&self) -> Option<&Document> {
        self.options.get_document("collation").ok()
    }

    pub(crate) fn ordering(&self) -> Result<crate::collation::Collation> {
        crate::collation::Collation::for_read(self.collation())
    }

    pub(crate) fn identifier_spec(&self) -> Document {
        if let Ok(spec) = self.options.get_document("clusteredIndex") {
            let mut spec = spec.clone();
            if let Ok(seconds) = self.options.get_i64("expireAfterSeconds") {
                spec.insert("expireAfterSeconds", crate::capped::number(seconds));
            }
            if let Some(locale) = self.collation() {
                spec.insert("collation", locale);
            }
            spec.insert("clustered", true);
            return spec;
        }
        let mut spec = Self::identifier_index_spec();
        spec.insert("v", self.identifier_version);
        if let Some(locale) = self.collation() {
            spec.insert("collation", locale);
        }
        spec
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_session_expiration_information_recovers_without_accepting_other_disagreements() {
        let spec = crate::index_spec::normalize(&doc! {
            "key": {"lastUse": 1}, "name": "lsidTTLIndex", "expireAfterSeconds": 1800
        })
        .unwrap();
        let mut information = crate::index_spec::information(&spec);
        information.insert("expireAfterSeconds", 5);
        let mut collection = Collection::new();
        collection.indexes.push(Index {
            id: ObjectId::new().bytes(),
            spec,
            information: Some(information),
            build: None,
        });
        let old = collection.encode().unwrap();
        let recovered = Collection::decode(&old).unwrap();
        assert_eq!(recovered.indexes[0].id, collection.indexes[0].id);
        assert_eq!(
            recovered.indexes[0]
                .information()
                .get_i32("expireAfterSeconds"),
            Ok(1800)
        );
        let durable = recovered.encode().unwrap();
        assert_ne!(old, durable);
        assert_eq!(
            Collection::decode(&durable).unwrap().encode().unwrap(),
            durable
        );
        collection.indexes[0]
            .information
            .as_mut()
            .unwrap()
            .insert("hidden", true);
        assert!(Collection::decode(&collection.encode().unwrap()).is_err());
        collection.indexes[0]
            .information
            .as_mut()
            .unwrap()
            .remove("hidden");
        collection.indexes[0].spec.insert("name", "anotherIndex");
        collection.indexes[0]
            .information
            .as_mut()
            .unwrap()
            .insert("name", "anotherIndex");
        assert!(Collection::decode(&collection.encode().unwrap()).is_err());
    }

    #[test]
    fn versioned_index_catalog_preserves_identity_specs_and_build_progress() {
        let mut collection = Collection::new();
        collection.sequence_keys = false;
        let old = collection.encode().unwrap();
        assert_eq!(
            bson::from_slice::<Document>(&old)
                .unwrap()
                .get_i32("version"),
            Ok(1)
        );
        assert!(Collection::decode(&old).unwrap().indexes.is_empty());
        let legacy = Collection::decode(&collection.id).unwrap();
        assert_eq!(legacy.id, collection.id);
        assert!(legacy.indexes.is_empty());

        let ready_spec = crate::index_spec::normalize(
            &doc! {"key": {"a": 1, "b": -1}, "name": "compound", "unique": true},
        )
        .unwrap();
        let pending_spec =
            crate::index_spec::normalize(&doc! {"key": {"c": -1}, "name": "pending"}).unwrap();
        let mut after = vec![1];
        after.extend(collection.id);
        after.extend([1, 2, 3]);
        collection.indexes = vec![
            Index {
                id: ObjectId::new().bytes(),
                spec: ready_spec.clone(),
                information: None,
                build: None,
            },
            Index {
                id: ObjectId::new().bytes(),
                spec: pending_spec.clone(),
                information: None,
                build: Some(IndexBuild {
                    uuid: Uuid::new(),
                    after: Some(after.clone()),
                    quorum: Some(Bson::String("votingMembers".into())),
                }),
            },
        ];
        let bytes = collection.encode().unwrap();
        assert_eq!(
            bson::from_slice::<Document>(&bytes)
                .unwrap()
                .get_i32("version"),
            Ok(2)
        );
        let restored = Collection::decode(&bytes).unwrap();
        assert_eq!(restored.id, collection.id);
        assert_eq!(restored.generation, collection.generation);
        assert_eq!(restored.uuid, collection.uuid);
        assert_eq!(restored.database_epoch, collection.database_epoch);
        assert_eq!(restored.indexes.len(), 2);
        assert_eq!(restored.indexes[0].id, collection.indexes[0].id);
        assert_eq!(
            crate::codec::encode(&restored.indexes[0].spec).unwrap(),
            crate::codec::encode(&ready_spec).unwrap()
        );
        assert!(restored.indexes[0].build.is_none());
        assert_eq!(restored.indexes[1].spec, pending_spec);
        let progress = restored.indexes[1].build.as_ref().unwrap();
        assert_eq!(
            progress.uuid,
            collection.indexes[1].build.as_ref().unwrap().uuid
        );
        assert_eq!(progress.after, Some(after));
        assert_eq!(
            progress.quorum.as_ref().and_then(Bson::as_str),
            Some("votingMembers")
        );
        assert_eq!(restored.encode().unwrap(), bytes);
    }

    #[test]
    fn index_catalog_rejects_conflicting_identities_and_malformed_build_state() {
        let mut collection = Collection::new();
        collection.sequence_keys = false;
        let mut base = bson::from_slice::<Document>(&collection.encode().unwrap()).unwrap();
        base.insert("version", 2);
        let id = ObjectId::new();
        let valid = doc! {"id":id,"spec":{"v":2,"key":{"a":1},"name":"a_1"}};
        let mut invalid = vec![doc! {}, doc! {"id":id,"spec":{"key":{},"name":"bad"}}];
        for value in [
            Bson::Null,
            Bson::Boolean(true),
            doc! {"uuid":1}.into(),
            doc! {"uuid":Uuid::new(),"after":1}.into(),
            doc! {"uuid":Uuid::new(),"quorum":-1}.into(),
            doc! {"uuid":Uuid::new(),"quorum":true}.into(),
            doc! {"uuid":Uuid::new(),"quorum":""}.into(),
        ] {
            let mut entry = valid.clone();
            entry.insert("build", value);
            invalid.push(entry);
        }
        let mut same_collection = valid.clone();
        same_collection.insert("id", ObjectId::from_bytes(collection.id));
        invalid.push(same_collection);
        for entry in invalid {
            let mut row = base.clone();
            row.insert("indexes", vec![entry]);
            assert!(
                Collection::decode(&bson::to_vec(&row).unwrap()).is_err(),
                "{row:?}"
            );
        }
        for same_name in [false, true] {
            let mut other = valid.clone();
            if same_name {
                other.insert("id", ObjectId::new());
            } else {
                other.insert("spec", doc! {"key":{"b":1},"name":"b_1"});
            }
            let mut row = base.clone();
            row.insert("indexes", vec![valid.clone(), other]);
            assert!(Collection::decode(&bson::to_vec(&row).unwrap()).is_err());
        }
        base.insert("indexes", vec![valid]);
        assert!(Collection::decode(&bson::to_vec(&base).unwrap()).is_ok());
    }

    #[test]
    fn catalog_batches_follow_reference_response_overhead() {
        let half = crate::MAX_BSON_BYTES / 2;
        // Captured from 8.0.38 listCollections over three collections whose
        // validators make each catalog entry the specified BSON size. Catalog
        // order is unspecified, so replay the reference's actual entry order.
        let cases = [
            (
                [half - 4; 3],
                usize::MAX,
                vec![(1, true), (1, true), (1, false)],
            ),
            (
                [half - 4, half - 5, half - 5],
                usize::MAX,
                vec![(2, true), (1, false)],
            ),
            ([half - 30; 3], 0, vec![(0, true), (2, true), (1, false)]),
            ([half - 30; 3], 1, vec![(1, true), (2, false)]),
            (
                [half - 30, half - 30, half - 29],
                1,
                vec![(1, true), (1, true), (1, false)],
            ),
        ];
        for (sizes, first, expected) in cases {
            let mut writer = SnapshotWriter::new().unwrap();
            for size in sizes {
                let mut row = bson::doc! {"payload": ""};
                let overhead = crate::codec::encode(&row).unwrap().len();
                row.insert("payload", "x".repeat(size - overhead));
                writer.push(&row).unwrap();
            }
            let mut snapshot = writer.finish().unwrap();
            let mut seen = 0;
            for (index, (count, more)) in expected.into_iter().enumerate() {
                let batch_size = if index == 0 { first } else { usize::MAX };
                let (rows, actual_more) = snapshot.page(batch_size).unwrap();
                assert_eq!((rows.len(), actual_more), (count, more));
                for row in rows {
                    assert_eq!(crate::codec::encode(&row).unwrap().len(), sizes[seen]);
                    seen += 1;
                }
            }
            assert_eq!(seen, sizes.len());
        }
    }
}
