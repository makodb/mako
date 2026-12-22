//! Single-shard transaction placement. A command's recovery token is opaque
//! input. Only the router's catalog and startup configuration choose peers.
use super::*;
use crate::storage::DocumentTransaction;
use std::collections::BTreeSet;

type Namespace = (String, Option<String>);
type Owner = Option<(String, String)>;

pub(crate) struct Route {
    owner: Owner,
    namespaces: BTreeSet<Namespace>,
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
        Ok(Self {
            owner,
            namespaces,
            wrote: false,
        })
    }

    pub(crate) fn remote(&self) -> bool {
        self.owner.is_some()
    }

    pub(crate) fn extend(&mut self, next: Self) -> Result<()> {
        if self.owner != next.owner {
            return Err(Error::unsupported(
                "Transaction requires multiple shard participants",
            ));
        }
        self.namespaces.extend(next.namespaces);
        Ok(())
    }

    /// Called under the router's placement guard. No catalog transaction is
    /// held while waiting on a network request.
    pub(crate) fn verify(&self, store: &Store, worker: &mut Worker) -> Result<()> {
        store.read_transaction(worker, |tx| {
            for ns in &self.namespaces {
                if locate(tx, ns)? != self.owner {
                    return Err(conflict());
                }
            }
            Ok(())
        })
    }

    pub(crate) fn send(
        &self,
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
        forward(peer, node, name, command, raw, sequences)
    }

    pub(crate) fn abort(&self, node: &Node, command: &Document) {
        if !self.remote() {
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

    pub(crate) fn token(&mut self, name: &str) -> Document {
        self.wrote |= matches!(
            canonical(name),
            "insert" | "delete" | "update" | "findAndModify"
        );
        if let Some((id, _)) = self.owner.as_ref().filter(|_| self.wrote) {
            doc! {"recoveryShardId": id}
        } else {
            Document::new()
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
            namespaces: BTreeSet::new(),
            wrote: false,
        };
        let mut selected = route("east", "rs/localhost:8001");
        assert!(selected.extend(route("west", "rs/localhost:8001")).is_err());
        assert!(selected.extend(route("east", "rs/localhost:8002")).is_err());
        assert!(selected
            .extend(Route {
                owner: None,
                ..route("", "")
            })
            .is_err());
        assert!(selected.token("find").is_empty());
        let token = selected.token("update");
        selected.extend(route("east", "rs/localhost:8001")).unwrap();
        assert_eq!(token, doc! {"recoveryShardId": "east"});
        assert_eq!(selected.token("getMore"), token);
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
