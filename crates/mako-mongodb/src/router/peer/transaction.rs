//! Transaction placement. A command's recovery token is opaque
//! input. Only the router's catalog and startup configuration choose peers.
use super::*;
use crate::storage::DocumentTransaction;
use bson::Timestamp;
use std::collections::BTreeSet;

type Namespace = (String, Option<String>);
type Owner = Option<(String, String)>;

#[derive(Default)]
pub(crate) struct Route {
    owner: Owner,
    namespaces: BTreeSet<Namespace>,
    local: BTreeSet<Namespace>,
    selected: bool,
    remote_at: Option<Timestamp>,
    started: bool,
    wrote: bool,
}

fn locate(tx: &mut DocumentTransaction<'_>, (db, coll): &Namespace) -> Result<Owner> {
    if let Some(coll) = coll {
        if let Some(row) = tx.routing_entry(db, coll)? {
            if tx.distributed(db, coll)?.is_some() {
                return Err(Error::unsupported(
                    "Transaction on a partitioned collection",
                ));
            }
            return tx.foreign_collection(&row);
        }
    }
    tx.remote_database(db)
}

fn namespaces(name: &str, command: &Document) -> BTreeSet<Namespace> {
    if name == "bulkWrite" {
        return command
            .get_array("nsInfo")
            .into_iter()
            .flatten()
            .filter_map(|n| {
                let (db, coll) = n.as_document()?.get_str("ns").ok()?.split_once('.')?;
                Some((db.into(), Some(coll.into())))
            })
            .collect();
    }
    let field = if name == "getMore" {
        "collection"
    } else {
        name
    };
    let coll = command.get_str(field).ok().map(str::to_owned);
    BTreeSet::from([(command.get_str("$db").unwrap_or("admin").into(), coll)])
}

impl Peer {
    /// Sample a verified voter. A lower bound must have been applied on
    /// this node before it can justify a no-op on the other one.
    pub(crate) fn applied(&self, node: &Node, lower: Option<Timestamp>) -> Result<Timestamp> {
        let mut session = self.connect(&node.config_address()?.0)?;
        let hello = session.checked(&doc! {"hello":1,"$db":"admin"})?;
        let at = hello
            .get_timestamp("operationTime")
            .map_err(|_| invalid())?;
        let Some(floor) = lower.filter(|t| *t > at) else {
            return Ok(at);
        };
        node.check_time("afterClusterTime", floor)?;
        let reply = session.checked(&doc! {
            "appendOplogNote":1,"data":{"msg":"causal shard read"},
            "$clusterTime":{"clusterTime":floor},"$db":"admin"
        })?;
        reply
            .get_timestamp("operationTime")
            .ok()
            .filter(|t| *t >= floor)
            .ok_or_else(invalid)
    }
}

impl Route {
    pub(crate) fn resolve(
        store: &Store,
        worker: &mut Worker,
        name: &str,
        command: &Document,
    ) -> Result<Self> {
        let namespaces = namespaces(name, command);
        let owner = store.read_transaction(worker, |tx| {
            for ns in &namespaces {
                if let Some(owner) = locate(tx, ns)? {
                    // The bulk envelope has two independent document sequences
                    // and can span owners. Never send a subset to either store.
                    if matches!(name, "bulkWrite" | "create" | "createIndexes") {
                        return Err(Error::unsupported(
                            "Unsupported remote transaction statement",
                        ));
                    }
                    return Ok(Some(owner));
                }
            }
            Ok(None)
        })?;
        Ok(if owner.is_some() {
            Self {
                owner,
                namespaces,
                selected: true,
                ..Self::default()
            }
        } else {
            Self {
                local: namespaces,
                ..Self::default()
            }
        })
    }

    pub(crate) fn remote(&self) -> bool {
        self.selected
    }

    /// Capture an instant shared by two independent clocks. The local
    /// snapshot must still be current after the peer reports its applied
    /// time. Otherwise the two samples might never have coexisted.
    /// Keep single-participant transactions available when we cannot
    /// obtain this extra timestamp. A subsequent enlistment must fail.
    pub(crate) fn pin(&mut self, node: &Node, local: Timestamp, lower: Option<Timestamp>) {
        let Some(peer) = node.shard_peer.as_ref().filter(|p| !p.config) else {
            return;
        };
        if let Ok(remote) = peer.applied(node, lower) {
            if node.last() == local {
                self.remote_at = Some(remote);
            }
        }
    }

    pub(crate) fn extend(&mut self, next: Self) -> Result<()> {
        if self.selected != next.selected && self.remote_at.is_none() {
            return Err(Error::unsupported(
                "No shared transaction snapshot is available",
            ));
        }
        if !next.namespaces.is_disjoint(&self.local)
            || !next.local.is_disjoint(&self.namespaces)
            || (self.owner.is_some() && next.owner.is_some() && self.owner != next.owner)
        {
            return Err(conflict());
        }
        self.selected = next.selected;
        if self.owner.is_none() {
            self.owner = next.owner;
        }
        self.namespaces.extend(next.namespaces);
        self.local.extend(next.local);
        Ok(())
    }

    pub(crate) fn forward(&self, name: &str, local_changes: bool) -> Result<bool> {
        if matches!(name, "commitTransaction" | "abortTransaction") {
            return Ok(self.started);
        }
        let write = matches!(
            canonical(name),
            "insert"
                | "delete"
                | "update"
                | "findAndModify"
                | "bulkWrite"
                | "create"
                | "createIndexes"
        );
        let second_writer = if self.selected {
            local_changes
        } else {
            self.wrote
        };
        if write
            && second_writer
            && (self.remote_at.is_none()
                || matches!(name, "create" | "createIndexes" | "bulkWrite"))
        {
            return Err(Error::unsupported(
                "Two writers require a shared snapshot and ordinary existing collections",
            ));
        }
        Ok(self.selected)
    }

    pub(crate) fn distributed_commit(&self, local_changes: bool) -> bool {
        local_changes && self.wrote
    }

    pub(crate) fn remote_writer(&self) -> bool {
        self.wrote
    }

    /// Called under the router's placement guard. No catalog transaction is
    /// held while waiting on a network request.
    pub(crate) fn verify(&self, store: &Store, worker: &mut Worker) -> Result<()> {
        store.read_transaction(worker, |tx| {
            for ns in &self.local {
                if locate(tx, ns)?.is_some() {
                    return Err(conflict());
                }
            }
            for ns in &self.namespaces {
                if locate(tx, ns)? != self.owner {
                    return Err(conflict());
                }
            }
            Ok(())
        })
    }

    pub(crate) fn send(
        &mut self,
        node: &Node,
        name: &str,
        command: &Document,
        raw: Option<&[u8]>,
        sequences: bool,
    ) -> Result<Document> {
        let (_, address) = self.owner.as_ref().ok_or_else(unavailable)?;
        let peer = node
            .shard_peer
            .as_ref()
            .filter(|peer| !peer.config && peer.address == *address)
            .ok_or_else(unavailable)?;
        if !self.started {
            self.started = true;
            if let Some(at) = self.remote_at {
                // The first operation here may be a continuation as seen
                // by the client. Start this participant at the pinned cut.
                let mut first = command.clone();
                first.remove("startOrContinueTransaction");
                first.insert("startTransaction", true);
                first.insert("readConcern", doc! {"level":"snapshot","atClusterTime":at});
                return forward(peer, node, name, &first, None, sequences);
            }
        }
        forward(peer, node, name, command, raw, sequences)
    }

    pub(crate) fn abort(&mut self, node: &Node, command: &Document) {
        if !self.started {
            return;
        }
        let mut abort = doc! {"abortTransaction": 1, "autocommit": false, "$db": "admin"};
        for field in [
            "lsid",
            "txnNumber",
            "apiVersion",
            "apiStrict",
            "apiDeprecationErrors",
        ] {
            if let Some(value) = command.get(field) {
                abort.insert(field, value.clone());
            }
        }
        // A disconnected participant will expire its uncommitted view.
        let _ = self.send(node, "abortTransaction", &abort, None, false);
    }

    pub(crate) fn token(&mut self, name: &str, local_changes: bool) -> Document {
        self.wrote |= self.selected
            && matches!(
                canonical(name),
                "insert" | "delete" | "update" | "findAndModify"
            );
        self.recovery_shard(local_changes)
            .map_or_else(Document::new, |id| doc! {"recoveryShardId":id})
    }

    pub(crate) fn recovery_shard(&self, local_changes: bool) -> Option<&str> {
        if let Some((id, _)) = self.owner.as_ref().filter(|_| self.wrote) {
            Some(id)
        } else if local_changes {
            Some("config")
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transaction_route_pins_both_name_and_address_until_the_end() {
        let route = |id: &str, address: &str| Route {
            owner: Some((id.to_owned(), address.to_owned())),
            selected: true,
            ..Route::default()
        };
        let mut selected = route("east", "rs/localhost:8001");
        assert!(selected.extend(route("west", "rs/localhost:8001")).is_err());
        assert!(selected.extend(route("east", "rs/localhost:8002")).is_err());
        assert!(selected.extend(Route::default()).is_err());
        assert!(selected.token("find", false).is_empty());
        assert_eq!(selected.recovery_shard(false), None);
        let token = selected.token("update", false);
        assert_eq!(selected.recovery_shard(false), Some("east"));
        selected.extend(route("east", "rs/localhost:8001")).unwrap();
        assert_eq!(token, doc! {"recoveryShardId": "east"});
        assert_eq!(selected.token("getMore", false), token);
    }

    #[test]
    fn transaction_route_requires_a_shared_snapshot_and_preserves_the_first_writer() {
        let other = || Route {
            owner: Some(("east".into(), "rs/localhost:8001".into())),
            selected: true,
            namespaces: namespaces("find", &doc! {"find":"x","$db":"d"}),
            ..Route::default()
        };
        let mut route = Route {
            remote_at: Some(Timestamp {
                time: 1,
                increment: 1,
            }),
            ..Route::default()
        };
        route.extend(other()).unwrap();
        assert!(route.forward("find", true).unwrap());
        assert!(route.forward("insert", true).unwrap());
        assert!(route.forward("create", true).is_err());
        assert_eq!(route.token("find", true), doc! {"recoveryShardId":"config"});
        let mut route = other();
        route.remote_at = Some(Timestamp {
            time: 1,
            increment: 2,
        });
        route.started = true;
        let token = route.token("insert", false);
        route.extend(Route::default()).unwrap();
        assert!(!route.forward("find", false).unwrap());
        assert!(!route.forward("delete", false).unwrap());
        assert!(route.distributed_commit(true));
        assert_eq!(route.recovery_shard(true), Some("east"));
        assert!(!route.distributed_commit(false));
        assert_eq!(route.token("find", false), token);
        assert!(route.forward("abortTransaction", false).unwrap());
        assert!(route.forward("commitTransaction", false).unwrap());
        assert!(route
            .extend(Route {
                local: other().namespaces,
                ..Route::default()
            })
            .is_err());
    }

    #[test]
    fn transaction_route_accounts_for_cursors_and_bulk_namespaces() {
        assert_eq!(
            namespaces(
                "getMore",
                &doc! {"getMore": 7_i64, "collection":"x", "$db":"d"}
            ),
            BTreeSet::from([("d".to_owned(), Some("x".to_owned()))])
        );
        assert_eq!(
            namespaces(
                "bulkWrite",
                &doc! {"nsInfo":[{"ns":"a.x"},{"ns":"b.x.y"},{"ns":"a.x"}]}
            ),
            BTreeSet::from([
                ("a".to_owned(), Some("x".to_owned())),
                ("b".to_owned(), Some("x.y".to_owned()))
            ])
        );
    }
}
