//! Validate manual placement requests against one committed config-shard
//! snapshot. A request whose destination already owns the range needs no
//! migration and must preserve the chunk history and version.
use super::*;
use super::{
    chunk::{find_key, normalize, options, ChunkMap},
    collection::format_key,
};
use crate::{compare::compare_documents as compare, storage::DocumentTransaction};
use std::time::Instant;

pub(super) enum Placement<'a> {
    Chunk { ns: &'a str, to: &'a str },
    Range { ns: &'a str, to: &'a str },
    Collection { ns: &'a str, to: &'a str },
    Remove { shard: &'a str },
}

fn legacy_bool(key: &str, value: &Bson) -> Result<bool> {
    value.as_bool().ok_or_else(|| {
        Error::new(
            14,
            "TypeMismatch",
            format!(
                "Field '{key}' should be a boolean value, but found: {}",
                crate::command::bson_type_name(value)
            ),
        )
    })
}
/// Placement::parse has already validated both accepted boolean spellings.
pub(super) fn wait_for_delete(cmd: &Document) -> bool {
    cmd.get_bool("waitForDelete").unwrap_or_else(|_| {
        cmd.contains_key("moveChunk") && cmd.get_bool("_waitForDelete") == Ok(true)
    })
}

fn required<'a>(cmd: &'a Document, name: &str, field: &str) -> Result<&'a str> {
    match cmd.get(field) {
        None | Some(Bson::Null | Bson::Undefined) => Err(missing(&format!("{name}.{field}"))),
        _ => string(cmd, name, field),
    }
}
fn check_bounds(value: &Bson) -> Result<()> {
    let bounds = value
        .as_array()
        .ok_or_else(|| wrong_type("moveChunk.bounds", value, "array"))?;
    for (i, v) in bounds.iter().enumerate() {
        if v.as_document().is_none() {
            return Err(wrong_type(&format!("moveChunk.bounds.{i}"), v, "object"));
        }
    }
    Ok(())
}

pub(super) fn namespace<'a>(cmd: &'a Document, name: &str, key: &str) -> Result<&'a str> {
    let missing_path = match name {
        "moveRange" => "clusterMoveRange",
        _ => name,
    };
    let value = match cmd.get(key) {
        None | Some(Bson::Null | Bson::Undefined) => {
            return Err(missing(&format!("{name}.{missing_path}")))
        }
        Some(v) => v
            .as_str()
            .ok_or_else(|| wrong_type(&format!("{name}.{name}"), v, "string"))?,
    };
    if let Some((db, coll)) = value.split_once('.') {
        if coll.is_empty() {
            return Ok(db);
        }
        if coll.starts_with('.') {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("Collection names cannot start with '.': {coll}"),
            ));
        }
    }
    Ok(value)
}

impl<'a> Placement<'a> {
    pub(super) fn parse(cmd: &'a Document, name: &str, key: &str) -> Result<Self> {
        if name == "removeShard" {
            return Ok(Self::Remove {
                shard: required(cmd, name, key)?,
            });
        }
        if name == "moveCollection" {
            crate::ddl_request::fields(
                cmd,
                name,
                &[
                    key,
                    "toShard",
                    "help",
                    "readConcern",
                    "writeConcern",
                    "maxTimeMS",
                ],
            )?;
            return Ok(Self::Collection {
                to: required(cmd, name, "toShard")?,
                ns: namespace(cmd, name, key)?,
            });
        }
        let chunk = name == "moveChunk";
        let dest = if chunk { "to" } else { "toShard" };
        let mut throttle = None;
        for (field, value) in cmd {
            let Some(field) = field.as_str() else {
                continue;
            };
            if field == "secondaryThrottle" || chunk && field == "_secondaryThrottle" {
                let v = legacy_bool(field, value)?;
                if throttle.is_none() || field == "secondaryThrottle" {
                    throttle = Some(v);
                }
                continue;
            }
            if chunk && matches!(field, "waitForDelete" | "_waitForDelete") {
                legacy_bool(field, value)?;
                continue;
            }
            if matches!(value, Bson::Null | Bson::Undefined) {
                continue;
            }
            let path = || format!("{name}.{field}");
            match field {
                "forceJumbo" | "waitForDelete" if value.as_bool().is_none() => {
                    return Err(wrong_type(&path(), value, "bool"))
                }
                "bounds" if chunk => check_bounds(value)?,
                "find" | "writeConcern" if chunk && value.as_document().is_none() => {
                    return Err(wrong_type(&path(), value, "object"))
                }
                "min" | "max" if !chunk && value.as_document().is_none() => {
                    return Err(wrong_type(&path(), value, "object"))
                }
                f if f == dest => {
                    let to = value
                        .as_str()
                        .ok_or_else(|| wrong_type(&path(), value, "string"))?;
                    if !chunk && to.is_empty() {
                        return Err(Error::new(4, "NoSuchKey", "Shard ID cannot be empty"));
                    }
                }
                _ => (),
            }
        }
        let to = required(cmd, name, dest)?;
        let ns = namespace(cmd, name, key)?;
        if chunk {
            if cmd
                .get_array("bounds")
                .is_ok_and(|bounds| bounds.len() != 2)
            {
                return Err(options("bounds can only have exactly 2 elements"));
            }
            if let Ok(concern) = cmd.get_document("writeConcern") {
                if throttle != Some(true) {
                    return Err(options(
                        "moveChunk writeConcern requires _secondaryThrottle to be true",
                    ));
                }
                if concern.is_empty() {
                    return Err(Error::new(
                        9,
                        "FailedToParse",
                        "write concern object cannot be empty",
                    ));
                }
            }
            Ok(Self::Chunk { ns, to })
        } else {
            Ok(Self::Range { ns, to })
        }
    }

    pub(super) fn execute(
        &self,
        node: &Node,
        store: &Store,
        worker: &mut Worker,
        cmd: &Document,
    ) -> Result<Document> {
        let start = Instant::now();
        let _binary = crate::collation::Collation::default().enter();
        if let Self::Chunk { ns, to } | Self::Range { ns, to } = *self {
            if let Some(peer) = node
                .shard_peer
                .as_ref()
                .filter(|p| !p.config && to != "config")
            {
                return peer.migrate(node, store, worker, ns, to, cmd);
            }
        }
        if let Self::Collection { ns, to } = *self {
            if let Some(peer) = node.shard_peer.as_ref().filter(|p| !p.config) {
                return peer.move_collection(node, store, worker, ns, to);
            }
        }
        if let Self::Remove { shard } = *self {
            if let Some(peer) = node.shard_peer.as_ref().filter(|p| !p.config) {
                let data = store.read_transaction(worker, |tx| {
                    Ok(tx
                        .get("config", "shards", &Bson::String(shard.into()))?
                        .is_some_and(|s| s.get_str("host") == Ok(&peer.address)))
                })?;
                if data {
                    peer.check_empty(&node.config_address()?.0)?;
                    return store
                        .transaction(worker, |tx| tx.drain_empty_shard(shard, &peer.address));
                }
            }
        }
        store.read_transaction(worker, |tx| self.resolve(tx, node, cmd, start))
    }

    fn resolve(
        &self,
        tx: &mut DocumentTransaction<'_>,
        node: &Node,
        cmd: &Document,
        start: Instant,
    ) -> Result<Document> {
        match *self {
            Self::Remove { shard } => {
                if !local_shard(tx, shard)? {
                    return Err(Error::new(
                        70,
                        "ShardNotFound",
                        format!("Shard {shard} not found"),
                    ));
                }
                Err(Error::new(
                    20,
                    "IllegalOperation",
                    concat!(
                        "Cannot remove the config server as a shard using removeShard. ",
                        "To transition the config shard to a dedicated config server use the ",
                        "transitionToDedicatedConfigServer command."
                    ),
                ))
            }
            Self::Collection { ns, .. } => {
                ddl_target(tx, ns)?;
                Err(Error::new(
                    20,
                    "IllegalOperation",
                    "Cannot move a collection until a second shard has been successfully added",
                ))
            }
            Self::Range { ns, to } => {
                if cmd.get_document("min").is_err() && cmd.get_document("max").is_err() {
                    return Err(options("Missing required parameter 'min' or 'max'"));
                }
                if !local_shard(tx, to)? {
                    return Err(Error::new(
                        70,
                        "ShardNotFound",
                        format!(
                            "Could not find destination shard :: caused by :: Shard {to} not found"
                        ),
                    ));
                }
                let (db, coll) = ns.split_once('.').unwrap_or((ns, ""));
                let Some(row) = tx.routing_entry(db, coll)? else {
                    return Err(Error::new(
                        26,
                        "NamespaceNotFound",
                        format!("collection {ns} not found"),
                    ));
                };
                if row.get_bool("unsplittable") == Ok(true) {
                    return Err(Error::new(
                        118,
                        "NamespaceNotSharded",
                        format!("Can't execute moveRange on unsharded collection {ns}"),
                    ));
                }
                if to != "config" {
                    return Err(Error::new(20,"IllegalOperation",concat!("Command request failed on source shard. :: caused by :: ",
                        "Cannot migrate data in a cluster before a second shard has been successfully added")));
                }
                node.check_router_concern(cmd)?;
                Ok(doc! {"ok":1.0})
            }
            Self::Chunk { ns, to } => {
                let map = ChunkMap::load(tx, ns, false)?;
                let query = cmd.get_document("find").ok();
                let bounds = cmd.get_array("bounds").is_ok();
                if query.is_some() == bounds {
                    return Err(options(if bounds {
                        "cannot specify bounds and query at the same time"
                    } else {
                        "need to specify query or bounds"
                    }));
                }
                if !local_shard(tx, to)? {
                    return Err(Error::new(
                        70,
                        "ShardNotFound",
                        "moveChunk destination shard does not exist",
                    ));
                }
                let i = target(&map, query, cmd)?;
                if map.chunks[i].get_str("shard") != Ok("config") {
                    return Err(crate::storage::routing::invalid());
                }
                Ok(
                    doc! {"millis":i32::try_from(start.elapsed().as_millis()).unwrap_or(i32::MAX),"ok":1.0},
                )
            }
        }
    }
}

pub(super) fn ddl_target<'a>(
    tx: &mut DocumentTransaction<'_>,
    ns: &'a str,
) -> Result<(&'a str, &'a str)> {
    let (db, coll) = ns.split_once('.').unwrap_or((ns, ""));
    if db.is_empty() {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            " is not a valid db name",
        ));
    }
    tx.database_version(db)?;
    if coll.is_empty() {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            format!("Namespace {ns} is not a valid collection name"),
        ));
    }
    if db == "config" {
        return Err(Error::new(
            20,
            "IllegalOperation",
            "Can't reshard a collection in the config database",
        ));
    }
    Ok((db, coll))
}

pub(super) fn local_shard(tx: &mut DocumentTransaction<'_>, name: &str) -> Result<bool> {
    let Some(shard) = tx.config_shard()? else {
        return Ok(false);
    };
    let address = shard
        .get_str("host")
        .map_err(|_| crate::storage::routing::invalid())?;
    Ok(name == "config"
        || name == address
        || address
            .split_once('/')
            .is_some_and(|(_, host)| host == name))
}

pub(super) fn target(map: &ChunkMap, query: Option<&Document>, cmd: &Document) -> Result<usize> {
    let key = map.key()?;
    if let Some(query) = query {
        let Some(point) = find_key(key, query)? else {
            return Err(Error::new(
                656450,
                "Location656450",
                format!("no shard key found in chunk query {}", format_key(query)?),
            ));
        };
        return map.locate(&point);
    }
    let (a, b) = chunk::bounds(cmd)?;
    let (Some(min), Some(max)) = (normalize(key, a), normalize(key, b)) else {
        return Err(Error::new(
            656451,
            "Location656451",
            format!(
                "shard key bounds [{},{}) are not valid for shard key pattern {}",
                format_key(a)?,
                format_key(b)?,
                format_key(key)?
            ),
        ));
    };
    let i = map.locate(&min)?;
    if !compare(map.point(i, "min")?, &min)?.is_eq()
        || !compare(map.point(i, "max")?, &max)?.is_eq()
    {
        return Err(Error::new(
            656452,
            "Location656452",
            format!(
                "no chunk found with the shard key bounds [{}, {})",
                format_key(&min)?,
                format_key(&max)?
            ),
        ));
    }
    Ok(i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_deletion_blocks_only_on_an_explicit_true_option() {
        let mut cmd = doc! {"moveChunk":"db.docs", "find":{"_id":4}, "to":"east"};
        assert!(!wait_for_delete(&cmd));
        for key in ["_waitForDelete", "waitForDelete"] {
            for flag in [false, true] {
                cmd.insert(key, flag);
                Placement::parse(&cmd, "moveChunk", "moveChunk").unwrap();
                assert_eq!(wait_for_delete(&cmd), flag);
            }
            cmd.insert(key, 1);
            assert!(Placement::parse(&cmd, "moveChunk", "moveChunk").is_err());
            cmd.remove(key);
        }
        assert!(!wait_for_delete(
            &doc! {"moveRange":"db.docs","toShard":"east","min":{"_id":0}}
        ));
    }

    #[test]
    fn migration_concern_requires_throttling_but_has_a_default() {
        for throttle in [None, Some(false), Some(true)] {
            let mut cmd = doc! {"moveChunk":"db.items", "find":{"code":4}, "to":"config"};
            if let Some(flag) = throttle {
                cmd.insert("_secondaryThrottle", flag);
            }
            assert!(Placement::parse(&cmd, "moveChunk", "moveChunk").is_ok());
            cmd.insert("writeConcern", doc! {"w":2});
            assert_eq!(
                Placement::parse(&cmd, "moveChunk", "moveChunk").is_ok(),
                throttle == Some(true)
            );
        }
    }
}
