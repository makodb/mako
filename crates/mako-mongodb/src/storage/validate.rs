//! Compare a committed collection snapshot with its actual ordered indexes.
//! Stored records supply the expected keys independently of the index scan.
use super::*;
use crate::{
    collection_validator::Validator,
    index_key::{MultikeyPaths, Pattern},
    read_metadata::check_deadline,
    validate::Request,
};

struct Expected<'a> {
    index: &'a crate::catalog::Index,
    pattern: Pattern,
    paths: MultikeyPaths,
    wildcard_paths: crate::wildcard::Paths,
    count: usize,
}

#[derive(Default)]
struct Records {
    count: usize,
    bytes: u64,
    invalid: usize,
    noncompliant: usize,
    schema_warning: bool,
    bson_warning: bool,
    wrong_key: bool,
    last_address: Option<Vec<u8>>,
}

fn conforming(document: &Document) -> bool {
    fn value(raw: &Bson) -> bool {
        match raw {
            Bson::RawString(_) | Bson::RawLegacy(_) => false,
            Bson::Document(document) => conforming(document),
            Bson::Array(values) => values.iter().all(value),
            Bson::JavaScriptCodeWithScope(script) => conforming(&script.scope),
            _ => true,
        }
    }
    document.source_field_names().is_none()
        && document
            .iter()
            .all(|(name, item)| name.as_str().is_some() && value(item))
}

impl Records {
    fn visit(
        &mut self,
        collection: &Collection,
        record: (&[u8], &[u8]),
        indexes: &mut [Expected<'_>],
        validator: Option<&Validator>,
        request: &Request<'_>,
    ) -> Result<()> {
        check_deadline(request.deadline)?;
        let (key, bytes) = record;
        self.count += 1;
        self.bytes = self.bytes.saturating_add(bytes.len() as u64);
        let Ok(document) = crate::codec::decode(bytes) else {
            self.invalid += 1;
            return Ok(());
        };
        let identifier = if let Some(id) = document.get("_id") {
            record_address::address(collection, id)?
        } else if collection.idless(request.collection) && collection.capped() {
            Vec::new()
        } else {
            self.invalid += 1;
            return Ok(());
        };
        let same_record = if collection.sequenced() {
            // A record address uses a 12-byte insertion sequence. The _id
            // tree independently checks the identifier and record address.
            key.len() == 25
                && key[13..] != [0u8; 12]
                && self.last_address.as_deref().is_none_or(|last| key <= last)
        } else if identifier.len() <= MAX_KEY_BYTES - 13 {
            key[13..] == identifier
        } else {
            let bucket = large_identifier_prefix(&collection.id, &identifier);
            key.len() == bucket.len() + 8 && key.starts_with(&bucket)
        };
        self.wrong_key |= !same_record;
        let mut noncompliant = false;
        if request.conformance && !conforming(&document) {
            self.bson_warning = true;
            noncompliant = true;
        }
        if let Some(validator) = validator {
            match validator.check(&document) {
                Ok(()) => (),
                Err(error) if error.code == 121 => {
                    noncompliant = true;
                    self.schema_warning = true;
                }
                Err(error) => return Err(error),
            }
        }
        self.noncompliant += usize::from(noncompliant);
        for expected in indexes {
            check_deadline(request.deadline)?;
            let keys = expected.pattern.keys_with_paths(&document)?;
            expected.count += keys.values.len();
            expected.wildcard_paths.extend(keys.wildcard_paths);
            for (path, seen) in expected.paths.iter_mut().zip(keys.multikey) {
                path.extend(seen);
            }
        }
        Ok(())
    }
}

fn number(n: usize) -> Bson {
    i32::try_from(n).map_or(Bson::Int64(n as i64), Bson::Int32)
}

#[derive(Default)]
struct Report {
    errors: Vec<String>,
    details: BTreeMap<String, (usize, Document)>,
    cleared: Vec<String>,
}

impl Report {
    fn metadata(&mut self, name: &str, tree: &mut Tree<'_, '_>, ready: bool) -> Result<()> {
        if let Err(error) = tree.validate_metadata(ready) {
            if !identifier_index::is_invalid(&error) {
                return Err(error);
            }
            self.errors.push(format!(
                "Index {name} is inconsistent with its collection metadata."
            ));
        }
        Ok(())
    }

    fn index(
        &mut self,
        name: &str,
        expected: usize,
        actual: Result<usize>,
        metadata_valid: bool,
    ) -> Result<()> {
        let (count, problem) = match actual {
            Err(error) if identifier_index::is_invalid(&error) => (
                0,
                Some(format!(
                    "Index {name} contains an invalid tree link, key or record reference."
                )),
            ),
            Err(error) => return Err(error),
            Ok(found) if found != expected => (
                found,
                Some(format!(
                    "Index {name} has {found} keys but the records require {expected}."
                )),
            ),
            Ok(found) if !metadata_valid => (
                found,
                Some(format!(
                    "Index {name} is inconsistent with its collection metadata."
                )),
            ),
            Ok(found) => (found, None),
        };
        let mut details = doc! {"valid":problem.is_none()};
        if let Some(problem) = problem {
            details.insert("errors", vec![problem.clone()]);
            self.errors.push(problem);
        }
        self.details.insert(name.to_owned(), (count, details));
        Ok(())
    }

    fn reply(
        mut self,
        request: &Request<'_>,
        collection: &Collection,
        records: &Records,
    ) -> Result<Document> {
        let mut output = doc! {
            "ns":format!("{}.{}",request.database,request.collection),
            "uuid":collection.uuid,
        };
        let mut warnings = Vec::new();
        if !request.metadata {
            if records.invalid != 0 {
                self.errors
                    .push("Detected invalid BSON records in the collection.".to_owned());
            }
            if records.schema_warning {
                warnings.push("Detected one or more documents not compliant with the collection's schema. Check logs for log id 5363500.");
            }
            if records.bson_warning {
                warnings.push("Detected one or more non-conformant BSON documents.");
            }
            let mut counts = Document::new();
            let mut details = Document::new();
            for (name, (count, entry)) in self.details {
                counts.insert(&name, number(count));
                details.insert(name, entry);
            }
            output.extend(doc! {
                "nInvalidDocuments":number(records.invalid),
                "nNonCompliantDocuments":number(records.noncompliant),
                "nrecords":number(records.count),
                "nIndexes":number(counts.len()),
                "keysPerIndex":counts,
                "indexDetails":details,
            });
        }
        if request.repair && !self.errors.is_empty() {
            return Err(Error::unsupported(
                "Repair of damaged Mako collections is not supported",
            ));
        }
        let repaired = !self.cleared.is_empty();
        warnings.extend(self.cleared.iter().map(String::as_str));
        output.extend(doc! {
            "valid":self.errors.is_empty(),
            "repaired":repaired,
            "warnings":warnings,
            "errors":self.errors,
            "extraIndexEntries":[],
            "missingIndexEntries":[],
            "corruptRecords":[],
        });
        if repaired {
            output.extend(doc! {
                "numRemovedCorruptRecords":0,
                "numRemovedExtraIndexEntries":0,
                "numInsertedMissingIndexEntries":0,
                "numDocumentsMovedToLostAndFound":0,
                "numOutdatedMissingIndexEntry":0,
            });
        }
        output.insert("ok", 1.0);
        Ok(output)
    }
}

impl Store {
    pub(crate) fn validate(
        &self,
        worker: &mut Worker,
        command: &Document,
        raw: Option<&[u8]>,
    ) -> Result<Document> {
        let Some(request) = Request::parse(command, raw)? else {
            return Ok(
                doc! {"help":format!("help for: validate {}",crate::validate::HELP),"ok":1.0},
            );
        };
        crate::operation::set_deadline(request.deadline);
        if request.repair && (self.replica.get().is_some() || self.group().is_some()) {
            return Err(Error::unsupported(
                "Collection repair requires a standalone server",
            ));
        }
        if !request.background {
            self.await_write_access()?;
        }
        if let Some(reply) =
            self.read_transaction(worker, |tx| tx.validate_collection(&request, false))?
        {
            return Ok(reply);
        }
        // A writer may have added new keys since the snapshot was opened.
        // Recompute current paths under the write gate before refreshing
        // multikey flags. Ordinary validations remain snapshot reads.
        self.transaction(worker, |tx| {
            tx.validate_collection(&request, true)?
                .ok_or_else(|| Error::new(1, "InternalError", "failed to refresh index metadata"))
        })
    }
}

impl DocumentTransaction<'_> {
    fn validate_collection(
        &mut self,
        request: &Request<'_>,
        refresh: bool,
    ) -> Result<Option<Document>> {
        let database = request.database;
        let physical;
        let resolved;
        let request = if self.logical_bucket(database, request.collection)?.is_some() {
            physical = format!("{}{}", crate::timeseries::PREFIX, request.collection);
            resolved = Request {
                collection: &physical,
                ..*request
            };
            &resolved
        } else {
            request
        };
        let name = request.collection;
        let collection = match self.lookup_collection(database, name) {
            Ok(Some(collection)) => collection,
            Ok(None) => {
                return Err(Error::new(
                    26,
                    "NamespaceNotFound",
                    format!("Collection '{database}.{name}' does not exist to validate."),
                ))
            }
            Err(problem) if problem.code == 166 => {
                return Err(Error::new(
                    166,
                    "CommandNotSupportedOnView",
                    "Cannot validate a view",
                ))
            }
            Err(error) => return Err(error),
        };
        let mut records = Records::default();
        let _scope = collection.ordering()?.enter();
        let mut report = Report::default();
        if request.metadata {
            if !collection.idless(name) {
                let mut primary = Tree::primary(&mut self.inner, self.table, &collection, true)?;
                report.metadata("_id_", &mut primary, true)?;
            }
            for index in &collection.indexes {
                check_deadline(request.deadline)?;
                let name = index.spec.get_str("name").expect("validated index name");
                let mut tree =
                    Tree::secondary(&mut self.inner, self.table, index.id, &index.spec, true)?;
                report.metadata(name, &mut tree, index.build.is_none())?;
            }
            return report.reply(request, &collection, &records).map(Some);
        }
        let mut indexes = Vec::new();
        for index in &collection.indexes {
            check_deadline(request.deadline)?;
            if index.build.is_none() {
                let pattern = Pattern::new(&index.spec)?;
                indexes.push(Expected {
                    index,
                    paths: pattern.empty_paths(),
                    wildcard_paths: Default::default(),
                    pattern,
                    count: 0,
                });
            }
        }
        let validator = if collection.options.get_str("validationLevel") == Ok("off") {
            None
        } else {
            let context = crate::expression::Context::with_cluster_time(self.clock.current())
                .with_database(database);
            collection
                .options
                .get_document("validator")
                .ok()
                .map(|predicate| Validator::parse(predicate, &context))
                .transpose()?
        };

        records.last_address = self.sequence_end(&collection)?;
        let prefix = identifier_index::prefix(1, &collection.id);
        let mut failure = None;
        self.inner.visit_read_only(
            self.table,
            &prefix,
            Some(&prefix_successor(&prefix)),
            false,
            |key, bytes| match records.visit(
                &collection,
                (key, bytes),
                &mut indexes,
                validator.as_ref(),
                request,
            ) {
                Ok(()) => true,
                Err(error) => {
                    failure = Some(error);
                    false
                }
            },
        )?;
        if let Some(error) = failure {
            return Err(error);
        }
        if collection.capped() {
            let usage = self.capped_usage(&collection.id)?;
            if usage.bytes != records.bytes || usage.count != records.count as u64 {
                report
                    .errors
                    .push("Capped collection counters differ from stored records.".to_owned());
            }
        }
        // Strict ordering, verified key provenance and the independent
        // expected cardinality together detect duplicate and missing keys.
        if !collection.idless(name) {
            let mut primary = Tree::primary(&mut self.inner, self.table, &collection, true)?;
            report.index(
                "_id_",
                records.count,
                primary.validate_index(&prefix, true, request),
                !records.wrong_key,
            )?;
            if collection.clustered() {
                // Validate the underlying tree, but it is part of the
                // collection and has no separate index statistics.
                report.details.remove("_id_");
            }
        } else if records.wrong_key {
            report
                .errors
                .push("Invalid profiler record key.".to_owned());
        }
        let mut stale = Vec::new();
        for expected in indexes {
            check_deadline(request.deadline)?;
            let spec = &expected.index.spec;
            let name = spec.get_str("name").expect("validated index name");
            let unique = spec.get_bool("unique").unwrap_or(false);
            let mut tree =
                Tree::secondary(&mut self.inner, self.table, expected.index.id, spec, true)?;
            let mut paths_valid = match tree.multikey_paths() {
                Ok(Some(paths)) => {
                    if expected.paths.iter().all(BTreeSet::is_empty)
                        && paths.iter().any(|path| !path.is_empty())
                    {
                        stale.push((expected.index, expected.pattern.empty_paths(), "Unset"));
                    } else if expected.paths.iter().any(|p| !p.is_empty())
                        && spec.get_document("key").is_ok_and(|key| {
                            key.values().any(|v| v.as_str() == Some("2dsphere_bucket"))
                        })
                    {
                        // Bucket geometry can generate multiple S2 cells
                        // without any traversed arrays. MongoDB refreshes
                        // that metadata on each foreground validation.
                        stale.push((expected.index, expected.paths.clone(), "Updated"));
                    }
                    expected
                        .paths
                        .iter()
                        .zip(paths)
                        .all(|(seen, saved)| seen.is_subset(&saved))
                }
                Ok(None) => true, // older trees did not persist array history
                Err(error) if identifier_index::is_invalid(&error) => false,
                Err(error) => return Err(error),
            };
            // Wildcard multikey metadata contributes to keysPerIndex even
            // when the last document containing an array has been removed.
            let metadata = if crate::wildcard::is_wildcard(spec) {
                match tree.wildcard_paths() {
                    Ok(saved) => {
                        paths_valid &= expected.wildcard_paths.is_subset(&saved);
                        saved.len()
                    }
                    Err(error) if identifier_index::is_invalid(&error) => {
                        paths_valid = false;
                        0
                    }
                    Err(error) => return Err(error),
                }
            } else {
                0
            };
            report.index(
                name,
                expected.count + metadata,
                tree.validate_index(&prefix, unique, request)
                    .map(|count| count + metadata),
                paths_valid,
            )?;
        }
        check_deadline(request.deadline)?;
        // Background checks inspect one committed snapshot. Never upgrade
        // that read to a metadata write, even for a stale multikey flag.
        if !request.background
            && !stale.is_empty()
            && records.invalid == 0
            && report.errors.is_empty()
        {
            if !refresh {
                return Ok(None);
            }
            for (index, paths, change) in stale {
                check_deadline(request.deadline)?;
                let mut tree =
                    Tree::secondary(&mut self.inner, self.table, index.id, &index.spec, false)?;
                tree.save_multikey_paths(&paths)?;
                let label = index.spec.get_str("name").expect("validated index name");
                report
                    .cleared
                    .push(format!("{change} index multikey metadata: {label}"));
            }
            self.cache_invalidations
                .push(crate::plan_cache::Invalidation::Collection(
                    database.into(),
                    name.into(),
                ));
        }
        report.reply(request, &collection, &records).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_damage(
        damage: impl FnOnce(&mut DocumentTransaction<'_>, &Collection, &[u8]) -> Result<()>,
    ) -> (Arc<Store>, Worker) {
        let store = Store::in_memory().unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.insert("check", "rows", &doc! {"_id":1,"a":[2,3]})
            })
            .unwrap();
        let index = crate::index_spec::normalize(&doc! {"key":{"a":1},"name":"a_1"}).unwrap();
        store
            .create_indexes(&mut worker, "check", "rows", &[index])
            .unwrap();
        assert_eq!(
            store
                .validate(&mut worker, &command(doc! {"full":true}), None)
                .unwrap()
                .get_bool("valid"),
            Ok(true)
        );
        store
            .transaction(&mut worker, |tx| {
                let collection = tx.lookup_collection("check", "rows")?.unwrap();
                let key = tx.key_for_record(&collection, &Bson::Int32(1))?;
                damage(tx, &collection, &key)
            })
            .unwrap();
        (store, worker)
    }

    fn command(flags: Document) -> Document {
        let mut command = doc! {"validate":"rows","$db":"check"};
        command.extend(flags);
        command
    }

    #[test]
    fn background_inspection_leaves_multikey_refresh_for_foreground() {
        let (store, mut worker) = with_damage(|tx, _, _| {
            assert!(tx.delete("check", "rows", &1.into())?);
            tx.insert("check", "rows", &doc! {"_id":2, "a":4})?;
            Ok(())
        });
        for background in [true, true, false] {
            let result = store
                .validate(&mut worker, &command(doc! {"background":background}), None)
                .unwrap();
            assert_eq!(result.get_bool("valid"), Ok(true));
            assert_eq!(result.get_bool("repaired"), Ok(!background));
            assert_eq!(result.get_i32("nrecords"), Ok(1));
        }
    }

    fn index_ok(result: &Document, name: &str) -> bool {
        assert_eq!(result.get_bool("valid"), Ok(false));
        assert_eq!(result.get_bool("repaired"), Ok(false));
        assert!(!result.get_array("errors").unwrap().is_empty());
        result
            .get_document("indexDetails")
            .unwrap()
            .get_document(name)
            .unwrap()
            .get_bool("valid")
            .unwrap()
    }

    #[test]
    fn detects_a_missing_record_counter_before_key_reuse() {
        let (store, mut worker) = with_damage(|tx, collection, _| {
            tx.inner.delete(
                tx.table,
                &super::super::record_address::counter_key(&collection.id),
            )?;
            Ok(())
        });
        let result = store
            .validate(&mut worker, &command(doc! {}), None)
            .unwrap();
        assert_eq!(result.get_bool("valid"), Ok(false));
        assert!(!index_ok(&result, "_id_"));
    }

    #[test]
    fn missing_identifier_does_not_hide_the_record_or_trigger_unsafe_repair() {
        let (store, mut worker) = with_damage(|tx, collection, _| {
            Tree::new(&mut tx.inner, tx.table, collection.id, false).remove(&doc! {"_id":1})
        });
        let metadata = store
            .validate(&mut worker, &command(doc! {"metadata":true}), None)
            .unwrap();
        assert_eq!(metadata.get_bool("valid"), Ok(true));
        assert!(!metadata.contains_key("nrecords"));
        let validate = command(doc! {});
        let result = store.validate(&mut worker, &validate, None).unwrap();
        assert!(!index_ok(&result, "_id_"));
        assert!(index_ok(&result, "a_1"));
        assert_eq!(result.get_i32("nrecords"), Ok(1));
        assert_eq!(
            result.get_document("keysPerIndex").unwrap(),
            &doc! {"_id_":0,"a_1":2}
        );
        assert!(store
            .validate(&mut worker, &command(doc! {"repair":true}), None)
            .is_err());
        assert_eq!(
            store.validate(&mut worker, &validate, None).unwrap(),
            result
        );
    }

    #[test]
    fn full_scan_includes_unreachable_index_storage() {
        for kind in [identifier_index::ENTRY_KIND, identifier_index::NODE_KIND] {
            let (store, mut worker) = with_damage(|tx, collection, _| {
                let mut key = identifier_index::prefix(kind, &collection.indexes[0].id);
                key.extend([42; 12]);
                tx.inner.put(tx.table, &key, b"orphan")?;
                Ok(())
            });
            let basic = store
                .validate(&mut worker, &command(doc! {}), None)
                .unwrap();
            assert_eq!(basic.get_bool("valid"), Ok(true));
            let full = store
                .validate(&mut worker, &command(doc! {"full":true}), None)
                .unwrap();
            assert!(index_ok(&full, "_id_"));
            assert!(!index_ok(&full, "a_1"));
        }
    }

    #[test]
    fn metadata_check_detects_unreadable_index_header() {
        for kind in [identifier_index::NODE_KIND, identifier_index::MULTIKEY_KIND] {
            let (store, mut worker) = with_damage(|tx, collection, _| {
                let key = identifier_index::prefix(kind, &collection.indexes[0].id);
                tx.inner.put(tx.table, &key, b"bad header")?;
                Ok(())
            });
            let metadata = store
                .validate(&mut worker, &command(doc! {"metadata":true}), None)
                .unwrap();
            assert_eq!(metadata.get_bool("valid"), Ok(false));
            assert_eq!(metadata.get_array("errors").unwrap().len(), 1);
            assert!(!metadata.contains_key("nrecords"));
            let result = store
                .validate(&mut worker, &command(doc! {}), None)
                .unwrap();
            assert!(!index_ok(&result, "a_1"));
        }
    }

    #[test]
    fn unreadable_record_counts_as_invalid() {
        let (store, mut worker) = with_damage(|tx, _, key| {
            tx.inner.put(tx.table, key, b"bad")?;
            Ok(())
        });
        let result = store
            .validate(&mut worker, &command(doc! {}), None)
            .unwrap();
        assert_eq!(result.get_i32("nInvalidDocuments"), Ok(1));
        assert!(!index_ok(&result, "_id_"));
        assert!(!index_ok(&result, "a_1"));
    }

    #[test]
    fn stale_keys_and_broken_locators_are_detected_even_when_counts_match() {
        for damage in 0..3 {
            let (store, mut worker) = with_damage(|tx, _, key| {
                match damage {
                    0 => tx.inner.put(
                        tx.table,
                        key,
                        &crate::codec::encode(&doc! {"_id":1,"a":[2,4]})?,
                    )?,
                    1 => {
                        let mut forward = key.to_vec();
                        forward[0] = RECORD_LOCATOR_ID_KIND;
                        tx.inner.put(tx.table, &forward, &[0; 12])?;
                    }
                    _ => {
                        let reverse = tx.record_locator(key, false)?.unwrap();
                        tx.inner.delete(tx.table, &reverse)?;
                    }
                }
                Ok(())
            });
            let result = store
                .validate(&mut worker, &command(doc! {}), None)
                .unwrap();
            assert!(index_ok(&result, "_id_"));
            assert!(!index_ok(&result, "a_1"));
        }
    }
}
