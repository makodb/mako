//! Quiescent two-owner index changes. Each shard owns its own catalog
//! transaction. An acknowledged local change survives a later peer failure.
use super::*;
use crate::{
    index_command::{Create, Drop},
    storage::{routing::evacuation::supported_index, DropScope},
};
use bson::Uuid;

pub(crate) enum IndexChange<'a> {
    Create(&'a Create),
    Drop(&'a Drop),
}

fn owners(
    store: &Store,
    worker: &mut Worker,
    db: &str,
    coll: &str,
) -> Result<Option<(String, Uuid)>> {
    store.read_transaction(worker, |tx| {
        let Some(map) = tx.distributed(db, coll)? else {
            return Ok(None);
        };
        let uuid = map.uuid()?;
        if tx.collection_read_identity(db, coll)?.map(|(_, id)| id) != Some(uuid) {
            return Err(conflict());
        }
        Ok(Some((map.address, uuid)))
    })
}

fn validate(request: &Create, command: &Document) -> Result<()> {
    if request.quorum.is_some()
        || ["txnNumber", "autocommit", "startTransaction"]
            .iter()
            .any(|k| command.contains_key(*k))
    {
        return Err(Error::unsupported(
            "Paired index builds require the default quorum outside a transaction",
        ));
    }
    for index in request.ordinary()? {
        if !supported_index(&index.finish_catalog(true, None)?) {
            return Err(Error::unsupported(
                "Expected an ordinary nonunique secondary index on the paired shards",
            ));
        }
    }
    Ok(())
}

fn combined(
    (local, first): (&str, Document),
    (remote, outcome): (&str, Result<Document>),
) -> Document {
    let second = match outcome {
        Ok(reply) => reply,
        Err(error) => {
            // The local operation completed. Never invent a reply for an
            // unreachable member or attribute a transport error to it.
            let mut reply = error.response();
            reply.insert("raw", doc! {local:first});
            return reply;
        }
    };
    let success = second.get_f64("ok") == Ok(1.0) || second.get_i32("ok") == Ok(1);
    let mut reply = if success {
        doc! {"ok":1.0}
    } else {
        second.clone()
    };
    if success {
        if let Some(error) = second
            .get("writeConcernError")
            .or_else(|| first.get("writeConcernError"))
        {
            reply.insert("writeConcernError", error);
        }
    }
    reply.insert("raw", doc! {local:first,remote:second});
    reply
}

fn single(owner: &str, reply: Document) -> Document {
    let mut result = reply.clone();
    result.insert("raw", doc! {owner:reply});
    result
}

impl IndexChange<'_> {
    fn local(&self, store: &Store, worker: &mut Worker, db: &str) -> Result<Document> {
        match self {
            Self::Create(request) => store.create_indexes_command(worker, db, request),
            Self::Drop(request) => store.transaction(worker, |tx| {
                tx.require_routed_database(db)?;
                tx.drop_indexes(db, &request.collection, &request.selection)
            })?,
        }
    }

    pub(crate) fn execute(
        self,
        store: &Store,
        worker: &mut Worker,
        db: &str,
        command: &Document,
        raw: Option<&[u8]>,
    ) -> Result<Document> {
        let (name, coll) = match self {
            Self::Create(request) => ("createIndexes", &request.collection),
            Self::Drop(request) => ("dropIndexes", &request.collection),
        };
        let paired = if active() && !matches!(db, "admin" | "config" | "local") {
            owners(store, worker, db, coll)?
        } else {
            None
        };
        let Some((address, uuid)) = paired else {
            return self.local(store, worker, db);
        };
        if let Self::Create(request) = self {
            validate(request, command)?;
        }
        let node = store.replica.get().ok_or_else(unavailable)?;
        let local = node.config_address()?.0;
        node.check_router_concern(command)?;
        // Check both identities before modifying either catalog. No storage
        // transaction is held during the network calls or another index build.
        let mut session = catalog::data_session(node, &address)?;
        if session.identity(db, coll)? != Some(uuid) {
            return Err(conflict());
        }
        node.check_writable_term()?;
        node.check_user_write()?;
        let first = if let Self::Drop(request) = self {
            let peer = session.indexes(db, coll, 101)?;
            node.check_writable_term()?;
            node.check_user_write()?;
            // A previous build or removal may have reached only one owner.
            // Do not issue a second removal on a verified absent definition.
            let dropped = store.transaction(worker, |tx| {
                tx.require_routed_database(db)?;
                let scope = tx.verify_drop_catalog(db, coll, uuid, &peer, &request.selection)?;
                if scope == DropScope::Peer {
                    return Ok(None);
                }
                let reply = tx.drop_indexes(db, coll, &request.selection)??;
                Ok(Some((scope, reply)))
            })?;
            match dropped {
                Some((DropScope::Local, reply)) => return Ok(single(&local, reply)),
                Some((_, reply)) => Some(reply),
                None => None,
            }
        } else {
            Some(self.local(store, worker, db)?)
        };
        let second = (|| {
            node.check_writable_term()?;
            node.check_user_write()?;
            if session.identity(db, coll)? != Some(uuid) {
                return Err(conflict());
            }
            let result = send_command(&mut session, name, command, raw, false)?;
            if session.identity(db, coll)? != Some(uuid)
                || owners(store, worker, db, coll)? != Some((address.clone(), uuid))
            {
                return Err(conflict());
            }
            Ok(result)
        })();
        match first {
            Some(reply) => Ok(combined((&local, reply), (&address, second))),
            None => second.map(|reply| single(&address, reply)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limited_to_nonunique_ready_secondary_definitions() {
        for spec in [
            doc! {"key":{"rank":1},"name":"r"},
            doc! {"key":{"reviewed":1},"name":"expire","expireAfterSeconds":600},
        ] {
            let cmd = doc! {"createIndexes":"c","indexes":[spec],"$db":"sample"};
            let request = Create::parse(&cmd).unwrap();
            assert!(validate(&request, &cmd).is_ok());
            assert!(validate(&request, &doc! {"txnNumber":1_i64}).is_err());
        }
        for spec in [
            doc! {"key":{"k":1},"name":"k","unique":true},
            doc! {"key":{"k":1},"name":"k","sparse":true},
            doc! {"key":{"a":1,"b":1},"name":"ab"},
            doc! {"key":{"k":"hashed"},"name":"h"},
        ] {
            let cmd = doc! {"createIndexes":"c","indexes":[spec],"$db":"sample"};
            assert!(validate(&Create::parse(&cmd).unwrap(), &cmd).is_err());
        }
    }

    #[test]
    fn preserve_both_raw_results_and_propagate_a_peer_failure() {
        let local = doc! {"ok":1.0,"numIndexesBefore":2,"numIndexesAfter":2};
        for remote in [
            doc! {"ok":1.0,"numIndexesBefore":1,"numIndexesAfter":2},
            doc! {"ok":1,"writeConcernError":{"code":64}},
            doc! {"ok":0.0,"code":85,"errmsg":"Index conflict"},
        ] {
            let reply = combined(("a", local.clone()), ("b", Ok(remote.clone())));
            let raw = reply.get_document("raw").unwrap();
            assert_eq!(raw.len(), 2);
            assert_eq!(raw.get_document("a"), Ok(&local));
            assert_eq!(raw.get_document("b"), Ok(&remote));
            for key in ["code", "errmsg", "writeConcernError"] {
                assert_eq!(reply.get(key), remote.get(key));
            }
            assert_eq!(
                reply.get_f64("ok"),
                Ok(if remote.contains_key("code") {
                    0.0
                } else {
                    1.0
                })
            );
        }
    }

    #[test]
    fn a_partial_removal_reports_only_the_owner_that_was_contacted() {
        for reply in [
            doc! {"ok":1.0,"nIndexesWas":3},
            doc! {"ok":0.0,"code":27,"errmsg":"missing"},
            doc! {"ok":1,"writeConcernError":{"code":64}},
        ] {
            let result = single("east", reply.clone());
            assert_eq!(result.get_document("raw"), Ok(&doc! {"east":&reply}));
            for (field, value) in &reply {
                assert_eq!(result.get(field.as_str().unwrap()), Some(value));
            }
        }
    }

    #[test]
    fn a_transport_failure_cannot_fabricate_a_peer_result() {
        let first = doc! {"ok":1.0, "numIndexesAfter":2};
        let reply = combined(("local", first.clone()), ("other", Err(unavailable())));
        assert_eq!(reply.get_i32("code"), Ok(96));
        assert_eq!(reply.get_document("raw"), Ok(&doc! {"local":first}));
    }
}
