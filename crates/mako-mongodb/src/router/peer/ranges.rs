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
        self.connect(&node.config_address()?.0)?
            .replicate(&s, &migration.copy)?;
        node.check_user_write()?;
        store.transaction(worker, |tx| tx.publish_range(&s, &migration))?;
        Ok(doc! {"millis":i32::try_from(start.elapsed().as_millis()).unwrap_or(i32::MAX),"ok":1.0})
    }
}

fn unsupported() -> Error {
    Error::unsupported(
        "This operation requires a single targeted _id write or a bounded distributed find",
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
        "find" | "getMore" | "killCursors" => return Ok(None),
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

impl Session {
    fn range_rows(&mut self, db: &str, coll: &str) -> Result<Vec<Document>> {
        let reply = self.checked(&doc! {"find":coll,"batchSize":257,"$db":db})?;
        let cursor = reply.get_document("cursor").map_err(|_| invalid())?;
        if cursor.get_i64("id") != Ok(0)
            || cursor.get_str("ns") != Ok(format!("{db}.{coll}").as_str())
        {
            return Err(invalid());
        }
        let batch = cursor.get_array("firstBatch").map_err(|_| invalid())?;
        if batch.len() > 256 || codec::encode(&reply)?.len() > 4 * 1024 * 1024 + 8192 {
            return Err(unsupported());
        }
        batch
            .iter()
            .map(|d| d.as_document().cloned().ok_or_else(invalid))
            .collect()
    }
}

pub(crate) struct Gathered {
    pub generation: [u8; 12],
    pub docs: Vec<Document>,
    pub partial: bool,
}

// A known member being unreachable can make a broadcast incomplete.
// Catalog, identity, command and decoding failures are still errors.
fn available(rows: Result<Vec<Document>>, allow_partial: bool) -> Result<Option<Vec<Document>>> {
    match rows {
        Err(error) if allow_partial && error.code == 6 => {
            operation::check_wait()?;
            Ok(None)
        }
        result => result.map(Some),
    }
}

pub(crate) fn gather(
    store: &Store,
    worker: &mut Worker,
    db: &str,
    coll: &str,
    filter: &Document,
    allow_partial: bool,
) -> Result<Option<Gathered>> {
    let Some((map, target, mut rows)) = store.read_transaction(worker, |tx| {
        let Some(map) = tx.distributed(db, coll)? else {
            return Ok(None);
        };
        let target = point(filter).map(|id| map.remote(id)).transpose()?;
        let mut docs = Vec::new();
        if target != Some(true) {
            for bytes in tx.bounded_rows(db, coll)? {
                let doc = codec::decode(&bytes)?;
                if !map.remote(doc.get("_id").ok_or_else(invalid)?)? {
                    docs.push(doc);
                }
            }
        }
        let (generation, _) = tx.collection_scan_identity(db, coll)?.ok_or_else(invalid)?;
        Ok(Some((
            map,
            target,
            Gathered {
                generation,
                docs,
                partial: false,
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
            .and_then(|mut peer| peer.range_rows(db, coll));
        let Some(remote) = available(result, allow_partial && target.is_none())? else {
            rows.partial = true;
            return Ok(Some(rows));
        };
        for doc in remote {
            if map.remote(doc.get("_id").ok_or_else(invalid)?)? {
                rows.docs.push(doc);
            }
        }
    }
    Ok(Some(rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_permission_and_unreachable_member_can_return_a_subset() {
        for allowed in [false, true] {
            let failure = network(std::io::ErrorKind::ConnectionRefused.into());
            if allowed {
                assert!(available(Err(failure), allowed).unwrap().is_none());
            } else {
                assert_eq!(available(Err(failure), allowed).unwrap_err().code, 6);
            }
            assert!(available(Err(invalid()), allowed).is_err());
            assert!(available(Err(unavailable()), allowed).is_err());
            assert!(available(Err(unsupported()), allowed).is_err());
            assert_eq!(
                available(Ok(Vec::new()), allowed).unwrap(),
                Some(Vec::new())
            );
        }
    }
}
