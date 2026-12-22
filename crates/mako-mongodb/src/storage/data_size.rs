//! Exact raw-record and estimated indexed-range sizes, without retained read sets.
use super::*;
use crate::data_size::Request;
use std::sync::TryLockError;
use std::time::{Duration, Instant};

impl Store {
    pub(crate) fn data_size(&self, worker: &mut Worker, request: &Request) -> Result<Document> {
        let started = Instant::now();
        if crate::router::active() {
            // Resolve the routing key and measure the index at one storage position.
            return self.read_transaction(worker, |tx| {
                request.check_deadline()?;
                tx.database_version(&request.database)?;
                // mongos resolves the database before validating paired bounds.
                if let Some(error) = request.bounds_error {
                    return Err(Error::bad_value(error));
                }
                if let Some(row) = tx.sharded_entry(&request.database, &request.collection)? {
                    let key = row.get_document("key").map_err(|_| routing::invalid())?;
                    request.check_shard_key(key)?;
                }
                let mut result = self.read_data_size(&mut tx.inner, request, started)?;
                result.remove("estimate");
                result.remove("maxReached");
                Ok(result)
            });
        }
        let guard = loop {
            request.check_deadline()?;
            match self.gate.try_lock() {
                Ok(guard) => break guard,
                Err(TryLockError::Poisoned(_)) => {
                    return Err(Error::new(1, "InternalError", "document store is poisoned"))
                }
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(1)),
            }
        };
        self.database.check_worker(worker)?;
        let mut transaction = worker.begin_snapshot_read()?;
        drop(guard);
        let result = self.read_data_size(&mut transaction, request, started);
        finish_snapshot_read(transaction, result)
    }

    fn read_data_size(
        &self,
        transaction: &mut Transaction<'_>,
        request: &Request,
        started: Instant,
    ) -> Result<Document> {
        // Read commands allow namespace bytes which the creation commands do
        // not yet accept. This key is constructed only after request validation.
        let mut key = vec![0];
        key.extend(request.database.as_bytes());
        key.push(0);
        key.extend(request.collection.as_bytes());
        let mut epoch_key = vec![3];
        epoch_key.extend(request.database.as_bytes());
        let epoch: [u8; 12] = match transaction.get_read_only(self.table, &epoch_key)? {
            None => [0; 12],
            Some(value) => value.try_into().map_err(|_| {
                Error::new(1, "InternalError", "invalid database generation record")
            })?,
        };
        self.reject_view_snapshot(transaction, &request.database, &request.collection, epoch)?;
        let metadata = transaction
            .get_read_only(self.table, &key)?
            .map(|bytes| Collection::decode(&bytes))
            .transpose()?;
        let mut result = Size::default();
        let Some(metadata) = metadata.filter(|metadata| metadata.database_epoch == epoch) else {
            return Ok(result.reply(started, None));
        };
        let mut total = Size::default();
        records(transaction, self.table, &metadata, request, |size| {
            total.add(size)?;
            Ok(request.estimate)
        })?;
        if total.count == 0 {
            return Ok(result.reply(started, None));
        }
        if request.min.is_empty() != request.max.is_empty() {
            return Err(Error::bad_value("Only one of min or max specified"));
        }
        if request.min.is_empty() && request.estimate {
            return Ok(total.reply(started, Some(true)));
        }
        let average = if request.estimate {
            total.bytes / total.count
        } else {
            0
        };
        if request.min.is_empty() {
            records(transaction, self.table, &metadata, request, |size| {
                result.next(size, request)
            })
            .map_err(executor_error)?;
        } else {
            let selection = select_index(
                transaction,
                self.table,
                &metadata,
                &request.pattern(),
                request,
            )?;
            let bounds = request.bounds(
                selection
                    .spec
                    .get_document("key")
                    .expect("catalog key pattern"),
            )?;
            let mut tree = if selection.primary {
                Tree::new(transaction, self.table, selection.id, true)
            } else {
                Tree::secondary(transaction, self.table, selection.id, &selection.spec, true)?
            };
            tree.visit_records(&bounds, !request.estimate, |bytes| {
                request.check_deadline()?;
                result.next(bytes.map_or(average, |row| row.len() as i64), request)
            })
            .map_err(executor_error)?;
        }
        request.check_deadline()?;
        Ok(result.reply(started, Some(request.estimate)))
    }
}

#[derive(Default)]
struct Size {
    bytes: i64,
    count: i64,
    max_reached: bool,
}
impl Size {
    fn add(&mut self, size: i64) -> Result<()> {
        self.bytes = self.bytes.checked_add(size).ok_or_else(overflow)?;
        self.count = self.count.checked_add(1).ok_or_else(overflow)?;
        Ok(())
    }
    fn next(&mut self, size: i64, request: &Request) -> Result<bool> {
        self.add(size)?;
        self.max_reached = (request.max_size != 0 && self.bytes > request.max_size)
            || (request.max_objects != 0 && self.count > request.max_objects);
        Ok(!self.max_reached)
    }
    fn reply(self, started: Instant, estimate: Option<bool>) -> Document {
        let millis = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
        let mut reply = doc! {"size": self.bytes, "numObjects": self.count, "millis": millis};
        if let Some(estimate) = estimate {
            reply.insert("estimate", estimate);
        }
        if self.max_reached {
            reply.insert("maxReached", true);
        }
        reply.insert("ok", 1.0);
        reply
    }
}

fn records(
    transaction: &mut Transaction<'_>,
    table: u64,
    metadata: &Collection,
    request: &Request,
    mut visitor: impl FnMut(i64) -> Result<bool>,
) -> Result<()> {
    // A limited scan must visit even overflow identifiers in cluster order.
    if metadata.clustered() && (request.max_objects != 0 || request.max_size != 0) {
        Tree::primary(transaction, table, metadata, true)?.visit_records(
            &crate::index_bounds::Bounds::all(),
            true,
            |bytes| {
                request.check_deadline()?;
                visitor(bytes.expect("requested the full record").len() as i64)
            },
        )?;
        return Ok(());
    }
    record_sizes(transaction, table, metadata, |size| {
        request.check_deadline()?;
        visitor(size)
    })
}

pub(super) fn record_sizes(
    transaction: &mut Transaction<'_>,
    table: u64,
    metadata: &Collection,
    visitor: impl FnMut(i64) -> Result<bool>,
) -> Result<()> {
    tree_sizes(transaction, table, &metadata.id, visitor)
}

pub(super) fn tree_sizes(
    transaction: &mut Transaction<'_>,
    table: u64,
    id: &[u8; 12],
    mut visitor: impl FnMut(i64) -> Result<bool>,
) -> Result<()> {
    let prefix = identifier_index::prefix(1, id);
    let mut failure = None;
    transaction.visit_read_only(
        table,
        &prefix,
        Some(&prefix_successor(&prefix)),
        false,
        |_, bytes| {
            let progress = visitor(bytes.len() as i64);
            match progress {
                Ok(next) => next,
                Err(error) => {
                    failure = Some(error);
                    false
                }
            }
        },
    )?;
    if let Some(error) = failure {
        Err(error)
    } else {
        Ok(())
    }
}

struct Selected {
    id: [u8; 12],
    spec: Document,
    primary: bool,
}
fn select_index(
    transaction: &mut Transaction<'_>,
    table: u64,
    metadata: &Collection,
    pattern: &Document,
    request: &Request,
) -> Result<Selected> {
    let identifier = metadata.identifier_spec();
    for (id, spec, primary, ready) in
        std::iter::once((&metadata.identifier, &identifier, true, true)).chain(
            metadata
                .indexes
                .iter()
                .map(|index| (&index.id, &index.spec, false, index.build.is_none())),
        )
    {
        request.check_deadline()?;
        if !ready
            || spec.get_bool("hidden") == Ok(true)
            || spec.get_bool("sparse") == Ok(true)
            || spec.contains_key("partialFilterExpression")
        {
            continue;
        }
        if spec
            .get_document("collation")
            .is_ok_and(|c| c.get_str("locale") != Ok("simple"))
        {
            continue;
        }
        let key = spec.get_document("key").expect("catalog key pattern");
        if pattern.len() > key.len() {
            continue;
        }
        let mut matches = true;
        for ((a_name, a_value), (b_name, b_value)) in pattern.iter().zip(key) {
            // The clustered key uses the record-store ordering for every
            // numeric direction. Secondary indexes require a matching prefix.
            let cluster_key = primary
                && metadata.clustered()
                && matches!(
                    a_value,
                    Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
                );
            if a_name != b_name
                || (!cluster_key
                    && crate::compare::compare(a_value, b_value)? != std::cmp::Ordering::Equal)
            {
                matches = false;
                break;
            }
        }
        if !matches {
            continue;
        }
        let mut tree = if primary {
            Tree::new(transaction, table, *id, true)
        } else {
            Tree::secondary(transaction, table, *id, spec, true)?
        };
        if !tree.root()?.is_some_and(|root| root.ready) {
            continue;
        }
        if !primary
            && !tree
                .multikey_paths()?
                .is_some_and(|paths| paths.iter().all(std::collections::BTreeSet::is_empty))
        {
            continue;
        }
        return Ok(Selected {
            id: *id,
            spec: spec.clone(),
            primary,
        });
    }
    Err(Error::new(
        96,
        "OperationFailed",
        "Couldn't find valid index containing key pattern",
    ))
}
fn overflow() -> Error {
    Error::new(1, "InternalError", "data size exceeds the numeric range")
}
fn executor_error(error: Error) -> Error {
    error.with_executor_context("Executor error while reading during dataSize command")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(extra: Document) -> Request {
        let mut command = doc! {"dataSize": "sizes.rows", "$db": "admin"};
        command.extend(extra);
        Request::parse(&command).unwrap()
    }

    #[test]
    fn collated_cluster_rejects_incompatible_data_size_bounds_without_losing_records() {
        use crate::document::{Context, Engine};
        let home = tempfile::tempdir().unwrap();
        let mut cx = Context::new(Engine::new(Store::open(home.path()).unwrap())).unwrap();
        let mut run = |mut body: Document| {
            body.insert("$db", "sizes");
            cx.execute(&body, 1)
        };
        let made = run(
            doc! {"create":"rows","clusteredIndex":{"key":{"_id":1},"unique":true},
            "collation":{"locale":"en","strength":1}},
        );
        assert_eq!(made.get_f64("ok"), Ok(1.0), "{made:?}");
        let ins = run(doc! {"insert":"rows","documents":[{"_id":5},{"_id":"Alpha"}]});
        assert_eq!(ins.get_i32("n"), Ok(2), "{ins:?}");
        let bounded = run(doc! {"dataSize":"sizes.rows","min":{"_id":1},"max":{"_id":10}});
        assert_eq!(bounded.get_i32("code"), Ok(96), "{bounded:?}");
        let all = run(doc! {"dataSize":"sizes.rows"});
        assert_eq!(all.get_i64("numObjects"), Ok(2), "{all:?}");
        let lookup = run(doc! {"find":"rows","filter":{"_id":"alpha"}});
        assert_eq!(
            lookup
                .get_document("cursor")
                .unwrap()
                .get_array("firstBatch")
                .unwrap(),
            &[Bson::Document(doc! {"_id":"Alpha"})]
        );
    }

    #[test]
    fn ranges_limits_and_estimates_follow_committed_raw_records_after_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let rows: Vec<_> = (0..8)
            .map(|id| doc! {"_id": id, "n": id, "text": "λ".repeat(id as usize + 1)})
            .collect();
        let sizes: Vec<i64> = rows
            .iter()
            .map(|row| crate::codec::encode(row).unwrap().len() as i64)
            .collect();
        let total: i64 = sizes.iter().sum();
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| {
                    tx.create_collection("sizes", "rows")?;
                    Ok(())
                })
                .unwrap();
            let empty = store
                .data_size(
                    &mut worker,
                    &request(doc! {"min": {"missing": 1}, "max": {"missing": 5}}),
                )
                .unwrap();
            assert_eq!(empty.get_i64("size").unwrap(), 0);
            assert!(!empty.contains_key("estimate"));
            store
                .transaction(&mut worker, |tx| {
                    for row in &rows {
                        tx.insert("sizes", "rows", row)?;
                    }
                    Ok(())
                })
                .unwrap();
            store
                .create_indexes(
                    &mut worker,
                    "sizes",
                    "rows",
                    &[doc! {"key": {"n": -1}, "name": "n_desc"}],
                )
                .unwrap();
            assert!(store
                .transaction(&mut worker, |tx| {
                    tx.delete("sizes", "rows", &Bson::Int32(3))?;
                    Err::<(), _>(Error::bad_value("rollback"))
                })
                .is_err());
            let before = store.database.applied().unwrap();
            let exact = store
                .data_size(
                    &mut worker,
                    &request(doc! {"min": {"n": 6}, "max": {"n": 2}, "keyPattern": {"n": -1}}),
                )
                .unwrap();
            assert_eq!(exact.get_i64("numObjects").unwrap(), 4);
            assert_eq!(
                exact.get_i64("size").unwrap(),
                sizes[3..7].iter().sum::<i64>()
            );
            let limited = store
                .data_size(
                    &mut worker,
                    &request(doc! {"min": {"_id": 1}, "max": {"_id": 7}, "maxObjects": 1}),
                )
                .unwrap();
            assert_eq!(limited.get_i64("numObjects").unwrap(), 2);
            assert_eq!(limited.get_i64("size").unwrap(), sizes[1] + sizes[2]);
            assert_eq!(limited.get_bool("maxReached"), Ok(true));
            let estimate = store.data_size(&mut worker, &request(doc! {"min": {"_id": 1}, "max": {"_id": 7}, "estimate": true, "maxObjects": 1})).unwrap();
            assert_eq!(estimate.get_i64("size").unwrap(), (total / 8) * 2);
            let all = store
                .data_size(
                    &mut worker,
                    &request(doc! {"estimate": true, "maxObjects": 1, "maxSize": 1}),
                )
                .unwrap();
            assert_eq!(all.get_i64("size").unwrap(), total);
            assert!(!all.contains_key("maxReached"));
            assert_eq!(store.database.applied().unwrap(), before);
            let guard = store.gate.lock().unwrap();
            let deadline = request(doc! {"maxTimeMS": 5});
            assert_eq!(
                store.data_size(&mut worker, &deadline).unwrap_err().code,
                50
            );
            drop(guard);
            assert_eq!(store.database.applied().unwrap(), before);
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let all = store.data_size(&mut worker, &request(doc! {})).unwrap();
        assert_eq!(all.get_i64("size").unwrap(), total);
        assert_eq!(all.get_i64("numObjects").unwrap(), 8);
        store
            .transaction(&mut worker, |tx| {
                tx.drop_database("sizes")?;
                tx.create_collection("sizes", "rows")
            })
            .unwrap();
        let all = store.data_size(&mut worker, &request(doc! {})).unwrap();
        assert_eq!(all.get_i64("size").unwrap(), 0);
        assert!(!all.contains_key("estimate"));
    }
}
