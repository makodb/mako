//! Placement maintenance commands on the embedded config shard.
use super::*;

pub(super) enum Maintenance<'a> {
    Reset,
    Repair(&'a str, &'a str, bool),
    Untrack(&'a str, &'a str),
    Recreate(&'a str, &'a str),
}

impl<'a> Maintenance<'a> {
    pub(super) fn parse(cmd: &'a Document, name: &str) -> Result<Option<Self>> {
        let Some(value) = cmd.get(name) else {
            return Ok(None);
        };
        let change = match name {
            "resetPlacementHistory" => Self::Reset,
            "repairShardedCollectionChunksHistory" => {
                let ns = value.as_str().ok_or_else(|| {
                    Error::bad_value(format!(
                        "collection name has invalid type {}",
                        crate::command::bson_type_name(value)
                    ))
                })?;
                crate::request_metadata::database_name(
                    ns.split_once('.').map_or(ns, |p| p.0).as_bytes(),
                )?;
                let (db, coll) = crate::data_size::split_namespace(ns)?;
                if coll.is_empty() || crate::data_size::invalid_database(db) {
                    return Err(Error::new(
                        73,
                        "InvalidNamespace",
                        format!("Invalid namespace specified '{ns}'"),
                    ));
                }
                Self::Repair(db, coll, cmd.get_bool("force") == Ok(true))
            }
            "untrackUnshardedCollection" => {
                if matches!(value, Bson::Null | Bson::Undefined) {
                    return Err(missing(
                        "untrackUnshardedCollection.clusterUntrackUnsplittableCollection",
                    ));
                }
                let ns = value.as_str().ok_or_else(|| {
                    wrong_type(
                        "untrackUnshardedCollection.untrackUnshardedCollection",
                        value,
                        "string",
                    )
                })?;
                crate::request_metadata::database_name(
                    ns.split_once('.').map_or(ns, |p| p.0).as_bytes(),
                )?;
                let (db, coll) = crate::data_size::split_namespace(ns)?;
                Self::Untrack(db, coll)
            }
            "recreateRangeDeletionTasks" => {
                let key = "recreateRangeDeletionTasks.skipEmptyRanges";
                match cmd.get("skipEmptyRanges") {
                    Some(Bson::Boolean(_)) => (),
                    None | Some(Bson::Null | Bson::Undefined) => return Err(missing(key)),
                    Some(value) => return Err(wrong_type(key, value, "bool")),
                }
                let db = cmd.get_str("$db").map_err(|_| missing("$db"))?;
                let coll = match value {
                    Bson::String(s) => s.as_str(),
                    v if crate::compare::rank(v) == 10 => {
                        if !crate::compare::compare(v, &Bson::Int32(1))?.is_eq() {
                            return Err(Error::bad_value("Invalid command format: the 'recreateRangeDeletionTasks' field must specify a collection name or 1"));
                        }
                        "$cmd.aggregate"
                    }
                    v => {
                        return Err(Error::new(
                            14,
                            "TypeMismatch",
                            format!(
                                "collection name has invalid type {}",
                                crate::command::bson_type_name(v)
                            ),
                        ))
                    }
                };
                crate::collection_stats::validate_namespace(db, coll)?;
                Self::Recreate(db, coll)
            }
            _ => return Ok(None),
        };
        Ok(Some(change))
    }

    pub(super) fn execute(
        self,
        node: &Node,
        store: &Store,
        worker: &mut Worker,
    ) -> Result<Document> {
        let _ordering = crate::collation::Collation::default().enter();
        match self {
            Self::Recreate(db, coll) => {
                store.read_transaction(worker, |tx| tx.check_owned_ranges(db, coll))?
            }
            Self::Untrack(db, coll) => {
                if crate::data_size::invalid_database(db) {
                    return Err(Error::new(
                        73,
                        "InvalidNamespace",
                        format!("{db} is not a valid db name"),
                    ));
                }
                if let Some(removed) =
                    store.transaction(worker, |tx| tx.untrack_collection(db, coll))?
                {
                    node.observed.untracked(removed);
                }
            }
            Self::Repair(db, coll, force) => {
                store.transaction(worker, |tx| tx.repair_history(db, coll, force))?
            }
            Self::Reset => store.transaction(worker, |tx| tx.reset_placement_history())?,
        }
        Ok(doc! {"ok":1.0})
    }
}
