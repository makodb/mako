//! Read complete catalogs on the startup-approved peer. Only use
//! already authenticated commands outside of storage transactions.
use super::*;
use crate::storage::routing::PeerCollections;
use std::collections::BTreeMap;

impl Peer {
    pub(in crate::router) fn database_collections(
        &self,
        local: &str,
        db: &str,
    ) -> Result<PeerCollections> {
        self.connect(local)?.database_collections(db, 101)
    }
}

pub(super) fn collection_uuid(spec: &Document) -> Result<[u8; 16]> {
    if spec.get_str("type") != Ok("collection") {
        return Err(failed("Move collections before changing the primary"));
    }
    let id = spec
        .get_document("info")
        .map_err(|_| invalid())?
        .get("uuid")
        .ok_or_else(invalid)?;
    crate::session::uuid("info.uuid", id)
}

pub(crate) fn read_indexes(
    node: &Node,
    host: &str,
    db: &str,
    name: &str,
) -> Result<BTreeMap<String, Document>> {
    data_session(node, host)?.indexes(db, name, 101)
}

pub(super) fn data_session(node: &Node, host: &str) -> Result<Session> {
    let peer = node
        .shard_peer
        .as_ref()
        .filter(|p| !p.config && p.address == host)
        .ok_or_else(|| failed("Cannot verify the shard for catalog inspection"))?;
    peer.connect(&node.config_address()?.0)
}

pub(crate) fn read_distribution(
    node: &Node,
    host: &str,
    db: &str,
    name: &str,
    uuid: [u8; 16],
) -> Result<(i64, i64)> {
    let mut session = data_session(node, host)?;
    let expected = Some(bson::Uuid::from_bytes(uuid));
    if session.identity(db, name)? != expected {
        return Err(invalid());
    }
    let reply =
        session.checked(&doc! {"dataSize":format!("{db}.{name}"),"estimate":false,"$db":db})?;
    if session.identity(db, name)? != expected {
        return Err(invalid());
    }
    exact_totals(&reply)
}

fn exact_totals(reply: &Document) -> Result<(i64, i64)> {
    let count = reply.get_i64("numObjects").map_err(|_| invalid())?;
    let bytes = reply.get_i64("size").map_err(|_| invalid())?;
    if count < 0
        || bytes < 0
        || count > bytes / 5
        || (count == 0 && bytes != 0)
        || reply.contains_key("maxReached")
        || (reply.contains_key("estimate") && reply.get_bool("estimate") != Ok(false))
    {
        return Err(invalid());
    }
    Ok((count, bytes))
}

impl Session {
    pub(super) fn database_collections(&mut self, db: &str, batch: i32) -> Result<PeerCollections> {
        let mut result = PeerCollections::new();
        let request = doc! {"listCollections":1,"cursor":{"batchSize":batch},"$db":db};
        self.visit_catalog(db, "$cmd.listCollections", request, batch, |name, spec| {
            if result
                .insert(name.to_owned(), collection_uuid(spec)?)
                .is_some()
            {
                return Err(invalid());
            }
            Ok(())
        })?;
        Ok(result)
    }

    pub(super) fn indexes(
        &mut self,
        db: &str,
        name: &str,
        batch: i32,
    ) -> Result<BTreeMap<String, Document>> {
        let mut result = BTreeMap::new();
        let request = doc! {"listIndexes":name,"cursor":{"batchSize":batch},"$db":db};
        self.visit_catalog(db, name, request, batch, |name, spec| {
            if spec.get_document("key").is_err()
                || result.insert(name.to_owned(), spec.clone()).is_some()
            {
                return Err(invalid());
            }
            Ok(())
        })?;
        Ok(result)
    }

    fn visit_catalog(
        &mut self,
        db: &str,
        collection: &str,
        mut request: Document,
        batch: i32,
        mut visit: impl FnMut(&str, &Document) -> Result<()>,
    ) -> Result<()> {
        let ns = format!("{db}.{collection}");
        let mut field = "firstBatch";
        loop {
            operation::check_wait()?;
            let reply = self.checked(&request)?;
            let cursor = reply.get_document("cursor").map_err(|_| invalid())?;
            if cursor.get_str("ns") != Ok(ns.as_str()) {
                return Err(invalid());
            }
            let rows = cursor.get_array(field).map_err(|_| invalid())?;
            for entry in rows {
                let spec = entry.as_document().ok_or_else(invalid)?;
                visit(spec.get_str("name").map_err(|_| invalid())?, spec)?;
            }
            let id = cursor.get_i64("id").map_err(|_| invalid())?;
            if id == 0 {
                return Ok(());
            }
            if rows.is_empty() {
                return Err(invalid());
            }
            field = "nextBatch";
            request = doc! {"getMore":id,"collection":collection,"batchSize":batch,"$db":db};
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distribution_requires_complete_nonnegative_exact_totals() {
        assert_eq!(
            exact_totals(&doc! {"numObjects":0_i64,"size":0_i64}).unwrap(),
            (0, 0)
        );
        assert_eq!(
            exact_totals(&doc! {"numObjects":3_i64,"size":123_i64,"estimate":false}).unwrap(),
            (3, 123)
        );
        for invalid in [
            doc! {"numObjects":3_i64,"size":123_i64,"estimate":true},
            doc! {"numObjects":3_i64,"size":123_i64,"maxReached":true},
            doc! {"numObjects":3_i64,"size":123.0},
            doc! {"numObjects":0_i64,"size":123_i64},
            doc! {"numObjects":1_i64,"size":-1_i64},
            doc! {"numObjects":-1_i64,"size":0_i64},
            doc! {"numObjects":3_i64,"size":14_i64},
            doc! {"numObjects":0_i64},
        ] {
            assert!(exact_totals(&invalid).is_err());
        }
    }
}
