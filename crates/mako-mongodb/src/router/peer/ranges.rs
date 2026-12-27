//! Range handoff and bounded queries over a pair of members.
//! The router owns merged cursors. Writes go only to their owning shard.
use super::*;
use crate::{
    router::{chunk::ChunkMap, placement},
    storage::routing::{movement::Source, partition::Distributed},
};

impl Peer {
    pub(in crate::router) fn migrate(
        &self,
        node: &Node,
        store: &Store,
        worker: &mut Worker,
        ns: &str,
        to: &str,
        cmd: &Document,
    ) -> Result<Document> {
        let start = Instant::now();
        let query = cmd.get_document("find").ok();
        let interval = cmd.contains_key("moveRange");
        if !interval && query.is_some() == cmd.contains_key("bounds") {
            return Err(Error::bad_value(
                "Select one chunk by bounds or by equality",
            ));
        }
        let (s, migration) = store.read_transaction(worker, |tx| {
            let (db, coll) = placement::ddl_target(tx, ns)?;
            let map = ChunkMap::load(tx, ns, false)?;
            let s = Source {
                db,
                coll,
                owner: to,
                peer: &self.address,
            };
            let migration = if interval {
                tx.prepare_interval(
                    &s,
                    map,
                    cmd.get_document("min").ok(),
                    cmd.get_document("max").ok(),
                )?
            } else {
                let index = placement::target(&map, query, cmd)?;
                tx.prepare_range(&s, map, index)?
            };
            Ok((s, migration))
        })?;
        node.check_user_write()?;
        node.check_router_concern(cmd)?;
        node.check_writable_term()?;
        self.copy_partition(&node.config_address()?.0, &migration.copy.document()?)?;
        node.check_writable_term()?;
        node.check_user_write()?;
        // Capture the configured delay at publication. A later parameter
        // change must not reset an existing range deletion's deadline.
        let blocking = placement::wait_for_delete(cmd);
        store.evacuation_write(worker, |tx| {
            let delay = (!blocking).then(|| node.limits.orphan_delay_millis());
            tx.publish_range(&s, &migration, delay)
        })?;
        Ok(doc! {"millis":i32::try_from(start.elapsed().as_millis()).unwrap_or(i32::MAX),"ok":1.0})
    }
}

fn unsupported() -> Error {
    Error::unsupported(
        "This operation requires a targeted _id write or a supported distributed read",
    )
}

fn point(filter: &Document) -> Option<&Bson> {
    let value = filter.get("_id")?;
    let id = match value {
        Bson::Document(ops) if ops.len() == 1 => ops.get("$eq")?,
        other => other,
    };
    matches!(id, Bson::Int32(_) | Bson::Int64(_)).then_some(id)
}

pub(super) fn route(
    map: &Distributed,
    name: &str,
    cmd: &Document,
) -> Result<Option<(String, bool)>> {
    if cmd.contains_key("autocommit") || cmd.contains_key("startTransaction") {
        return Err(unsupported());
    }
    let field = match name {
        "find" | "getMore" | "killCursors" | "count" | "distinct" => return Ok(None),
        // The common catalog can be read on the local owner. The ordinary
        // index dispatcher plans a build on both owners after validation.
        "listIndexes" | "createIndexes" | "dropIndexes" if !cmd.contains_key("txnNumber") => {
            return Ok(None)
        }
        "aggregate" if read_pipeline(cmd) => return Ok(None),
        "findAndModify" => {
            // Dispatch the complete operation, including extra predicates,
            // projection and return image, to the owner of the immutable key.
            let id = cmd
                .get_document("query")
                .ok()
                .and_then(point)
                .ok_or_else(unsupported)?;
            return Ok(map.remote(id)?.then(|| (map.address.clone(), true)));
        }
        "insert" => "documents",
        "update" => "updates",
        "delete" => "deletes",
        _ => return Err(unsupported()),
    };
    let items = cmd.get_array(field).map_err(|_| unsupported())?;
    let targets = destinations(map, name, items)?;
    let remote = *targets.first().ok_or_else(unsupported)?;
    if targets.iter().any(|&item| item != remote) {
        // The ordinary command dispatcher parses the full batch before
        // executing the two-owner plan under the same admission guard.
        if cmd.contains_key("txnNumber") {
            return Err(unsupported());
        }
        return Ok(None);
    }
    Ok(remote.then(|| (map.address.clone(), true)))
}

pub(super) fn destinations(map: &Distributed, name: &str, items: &[Bson]) -> Result<Vec<bool>> {
    items
        .iter()
        .map(|value| {
            let item = value.as_document().ok_or_else(unsupported)?;
            let id = if name == "insert" {
                item.get("_id")
            } else {
                item.get_document("q").ok().and_then(point)
            }
            .ok_or_else(unsupported)?;
            map.remote(id)
        })
        .collect()
}

fn read_pipeline(cmd: &Document) -> bool {
    !cmd.contains_key("explain")
        && !cmd.contains_key("hint")
        && cmd.get_array("pipeline").is_ok_and(|stages| {
            stages.iter().all(|stage| {
                stage.as_document().is_some_and(|d| {
                    d.len() == 1
                        && matches!(
                            d.keys().next().and_then(bson::FieldName::as_str),
                            Some(
                                "$match"
                                    | "$group"
                                    | "$sort"
                                    | "$skip"
                                    | "$limit"
                                    | "$project"
                                    | "$count"
                            )
                        )
                })
            })
        })
}

// This is a fetch size. The sender's migration copy budget is unrelated to
// the number or size of rows a collection can accumulate after publication.
const PAGE: i32 = 128;

fn page(mut reply: Document, ns: &str, previous: i64) -> Result<(i64, Vec<Bson>)> {
    let Some(Bson::Document(mut cursor)) = reply.remove("cursor") else {
        return Err(invalid());
    };
    let id = cursor.get_i64("id").map_err(|_| invalid())?;
    let field = if previous == 0 {
        "firstBatch"
    } else {
        "nextBatch"
    };
    let Some(Bson::Array(batch)) = cursor.remove(field) else {
        return Err(invalid());
    };
    if cursor.get_str("ns") != Ok(ns)
        || (previous != 0 && id != 0 && id != previous)
        || (id != 0 && batch.is_empty())
        || batch.len() > PAGE as usize
    {
        return Err(invalid());
    }
    Ok((id, batch))
}

impl Session {
    fn range_rows(
        &mut self,
        db: &str,
        coll: &str,
        key: Option<&Bson>,
        mut visit: impl FnMut(Document) -> Result<()>,
    ) -> Result<()> {
        let ns = format!("{db}.{coll}");
        let mut request = doc! {"find":coll,"batchSize":PAGE,"$db":db};
        if let Some(id) = key {
            request.insert("filter", doc! {"_id":id});
        }
        let mut cursor = 0;
        loop {
            let (next, batch) = page(self.checked(&request)?, &ns, cursor)?;
            let result = batch.into_iter().try_for_each(|row| {
                operation::check_wait()?;
                match row {
                    Bson::Document(doc) => visit(doc),
                    _ => Err(invalid()),
                }
            });
            if next == 0 {
                return result;
            }
            if let Err(error) = result {
                // A local predicate, projection or sort may fail while the
                // shard still holds records for the next batch.
                let _ = self.exchange(&doc! {"killCursors":coll,"cursors":[next],"$db":db});
                return Err(error);
            }
            cursor = next;
            request = doc! {"getMore":cursor,"collection":coll,"batchSize":PAGE,"$db":db};
        }
    }
}

pub(crate) struct Gathered<T> {
    pub generation: [u8; 12],
    pub output: T,
    pub partial: bool,
    pub owner: String,
    pub target: Option<bool>,
}

// A known member being unreachable can make a broadcast incomplete.
// Catalog, identity, command and decoding failures are still errors.
fn partial(result: Result<()>, allow_partial: bool) -> Result<bool> {
    match result {
        Err(error) if allow_partial && error.code == 6 => {
            operation::check_wait()?;
            Ok(true)
        }
        result => result.map(|_| false),
    }
}

/// Produce one owned row at a time for the caller's bounded accumulator.
/// Finish the local read transaction before opening a socket to the peer.
pub(crate) fn gather<T>(
    store: &Store,
    worker: &mut Worker,
    namespace: (&str, &str),
    filter: &Document,
    allow_partial: bool,
    start: impl FnOnce() -> Result<T>,
    mut visit: impl FnMut(&mut T, Document, bool) -> Result<()>,
) -> Result<Option<Gathered<T>>> {
    let (db, coll) = namespace;
    let key = point(filter);
    let Some((map, target, mut rows)) = store.read_transaction(worker, |tx| {
        let Some(map) = tx.distributed(db, coll)? else {
            return Ok(None);
        };
        let target = key.map(|id| map.remote(id)).transpose()?;
        let (generation, _) = tx.collection_scan_identity(db, coll)?.ok_or_else(invalid)?;
        let mut output = start()?;
        if let Some(id) = key {
            if target == Some(false) {
                if let Some(row) = tx.get(db, coll, id)? {
                    visit(&mut output, row, false)?;
                }
            }
        } else {
            let mut after = None;
            loop {
                let batch = tx.scan_batch(db, coll, after.as_deref(), PAGE as usize)?;
                after = batch.rows.last().map(|(key, _)| key.clone());
                for (_, doc) in batch.rows {
                    operation::check_wait()?;
                    if !map.remote(doc.get("_id").ok_or_else(invalid)?)? {
                        visit(&mut output, doc, false)?;
                    }
                }
                if !batch.has_more {
                    break;
                }
                if after.is_none() {
                    return Err(invalid());
                }
            }
        }
        let owner = map.owner.clone();
        Ok(Some((
            map,
            target,
            Gathered {
                generation,
                output,
                partial: false,
                owner,
                target,
            },
        )))
    })?
    else {
        return Ok(None);
    };
    if target != Some(false) {
        let node = store.replica.get().ok_or_else(unavailable)?;
        let peer = node
            .shard_peer
            .as_ref()
            .filter(|p| !p.config && p.address == map.address)
            .ok_or_else(unavailable)?;
        let result = peer
            .connect(&node.config_address()?.0)
            .and_then(|mut peer| {
                peer.range_rows(db, coll, key, |doc| {
                    if map.remote(doc.get("_id").ok_or_else(invalid)?)? {
                        visit(&mut rows.output, doc, true)?;
                    }
                    Ok(())
                })
            });
        rows.partial = partial(result, allow_partial && target.is_none())?;
    }
    Ok(Some(rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_pipeline_never_executes_a_write_or_opens_a_foreign_collection() {
        for key in [
            "$out",
            "$merge",
            "$lookup",
            "$unionWith",
            "$changeStream",
            "$collStats",
            "$documents",
        ] {
            let stage = doc! {key:"other"};
            assert!(!read_pipeline(&doc! {"pipeline":[{"$match":{}},stage]}));
        }
        assert!(!read_pipeline(
            &doc! {"pipeline":[{"$match":{}, "$out":"other"}]}
        ));
        assert!(!read_pipeline(&doc! {"pipeline":[],"hint":"_id_"}));
        assert!(read_pipeline(
            &doc! {"pipeline":[{"$match":{}},{"$group":{"_id":1,"n":{"$sum":1}}}]}
        ));
    }

    #[test]
    fn a_single_immutable_id_targets_an_atomic_write_even_with_residual_conditions() {
        for query in [
            doc! {"_id":0, "label":"old"},
            doc! {"_id":{"$eq":0_i64}, "rank":{"$gt":2}},
        ] {
            assert!(point(&query).is_some());
        }
        for query in [
            doc! {"label":"old"},
            doc! {"_id":{"$gte":0}},
            doc! {"_id":{"$eq":0,"$lt":4}},
            doc! {"_id":{"$in":[0,20]}},
        ] {
            assert!(point(&query).is_none());
        }
    }

    #[test]
    fn only_explicit_permission_and_unreachable_member_can_return_a_subset() {
        for allowed in [false, true] {
            let failure = network(std::io::ErrorKind::ConnectionRefused.into());
            if allowed {
                assert!(partial(Err(failure), allowed).unwrap());
            } else {
                assert_eq!(partial(Err(failure), allowed).unwrap_err().code, 6);
            }
            assert!(partial(Err(invalid()), allowed).is_err());
            assert!(partial(Err(unavailable()), allowed).is_err());
            assert!(partial(Err(unsupported()), allowed).is_err());
            assert!(!partial(Ok(()), allowed).unwrap());
        }
    }

    #[test]
    fn continuation_belongs_to_the_original_namespace_and_handle() {
        let first = doc! {"cursor":{"id":9_i64,"ns":"db.items","firstBatch":[{"_id":1}]}};
        let last = doc! {"cursor":{"id":0_i64,"ns":"db.items","nextBatch":[]}};
        assert_eq!(page(first.clone(), "db.items", 0).unwrap().0, 9);
        assert_eq!(page(last.clone(), "db.items", 9).unwrap().0, 0);
        assert!(page(first.clone(), "db.items", 9).is_err());
        assert!(page(first, "db.other", 0).is_err());
        assert!(page(last, "db.items", 0).is_err());
        for cursor in [
            doc! {"id":8_i64,"ns":"db.items","nextBatch":[{"_id":1}]},
            doc! {"id":9_i64,"ns":"db.items","nextBatch":[]},
            doc! {"id":0_i64,"ns":"db.items","nextBatch":vec![doc!{}; PAGE as usize + 1]},
        ] {
            assert!(page(doc! {"cursor":cursor}, "db.items", 9).is_err());
        }
    }
}
