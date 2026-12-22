//! A move waits without holding the placement gate or a storage
//! transaction. Cancellation and the start of publication are serialized.
use super::*;
use crate::storage::routing::movement::{Copy, Source};
use crate::storage::routing::PeerCollections;
use bson::Uuid;
use std::sync::{Condvar, MutexGuard};

#[derive(Default)]
pub(super) struct Transfer {
    job: Mutex<Option<Job>>,
    changed: Condvar,
}

struct Job {
    id: Uuid,
    ns: String,
    cancelled: bool,
    publishing: bool,
}

struct Registration<'a>(&'a Transfer);

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        let mut state = self.0.job.lock().unwrap_or_else(|e| e.into_inner());
        *state = None;
        self.0.changed.notify_all();
    }
}

impl Transfer {
    fn lock(&self) -> Result<MutexGuard<'_, Option<Job>>> {
        self.job.lock().map_err(|_| conflict())
    }

    pub(super) fn active(&self) -> Result<bool> {
        Ok(self.lock()?.is_some())
    }

    fn register(&self, ns: &str) -> Result<Registration<'_>> {
        let mut guard = self.lock()?;
        if guard.is_some() {
            return Err(conflict());
        }
        *guard = Some(Job {
            id: Uuid::new(),
            ns: ns.into(),
            cancelled: false,
            publishing: false,
        });
        Ok(Registration(self))
    }

    fn pause<'a>(
        &self,
        state: MutexGuard<'a, Option<Job>>,
        wait: Duration,
    ) -> Result<MutexGuard<'a, Option<Job>>> {
        operation::check_wait()?;
        Ok(self
            .changed
            .wait_timeout(state, wait.min(Duration::from_millis(25)))
            .map_err(|_| conflict())?
            .0)
    }

    fn wait(&self, deadline: Instant) -> Result<()> {
        let mut guard = self.lock()?;
        loop {
            if guard.as_ref().ok_or_else(conflict)?.cancelled {
                return Err(aborted());
            }
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return Ok(());
            };
            guard = self.pause(guard, left)?;
        }
    }

    fn start_publish(&self) -> Result<()> {
        let mut guard = self.lock()?;
        let job = guard.as_mut().ok_or_else(conflict)?;
        if job.cancelled {
            return Err(aborted());
        }
        job.publishing = true;
        Ok(())
    }
}

fn aborted() -> Error {
    Error::new(341, "ReshardCollectionAborted", "Collection move aborted")
}

impl Peer {
    pub(in crate::router) fn database_collections(
        &self,
        local: &str,
        db: &str,
    ) -> Result<PeerCollections> {
        self.connect(local)?.database_collections(db, 101)
    }

    pub(in crate::router) fn abort_move(&self, ns: &str) -> Result<bool> {
        let mut guard = self.transfer.lock()?;
        let Some(job) = guard.as_mut().filter(|j| j.ns == ns) else {
            return Ok(false);
        };
        if job.publishing {
            return Err(conflict());
        }
        let id = job.id;
        job.cancelled = true;
        self.transfer.changed.notify_all();
        while guard.as_ref().is_some_and(|j| j.id == id) {
            guard = self.transfer.pause(guard, Duration::from_millis(25))?;
        }
        Ok(true)
    }

    pub(in crate::router) fn move_collection(
        &self,
        node: &Node,
        store: &Store,
        worker: &mut Worker,
        ns: &str,
        to: &str,
    ) -> Result<Document> {
        let local = node.config_address()?.0;
        let (_registration, source, uuid) = {
            let _gate = acquire(|| self.changes.try_write())?;
            let registration = self.transfer.register(ns)?;
            let (source, uuid) = store.read_transaction(worker, |tx| {
                let (db, coll) = placement::ddl_target(tx, ns)?;
                let source = Source {
                    db,
                    coll,
                    peer: &self.address,
                    owner: to,
                };
                let uuid = tx.move_source(&source)?;
                tx.copy_source(&source, uuid)?;
                Ok((source, uuid))
            })?;
            self.connect(&local)?.vacant(&source)?;
            (registration, source, uuid)
        };
        let delay = Duration::from_millis(node.limits.reshard_millis().max(300_000) as u64);
        self.transfer.wait(Instant::now() + delay)?;

        // Include the edits made during the move. Never wait for the
        // peer with a local read or write transaction still open.
        let _gate = loop {
            operation::check_wait()?;
            match self.changes.try_write() {
                Ok(g) => break g,
                Err(std::sync::TryLockError::WouldBlock) => self
                    .transfer
                    .wait(Instant::now() + Duration::from_millis(10))?,
                Err(_) => return Err(conflict()),
            }
        };
        self.transfer.start_publish()?;
        node.check_user_write()?;
        let copy = store.read_transaction(worker, |tx| tx.copy_source(&source, uuid))?;
        let recipient = self.connect(&local)?.replicate(&source, &copy)?;
        node.check_user_write()?;
        store.transaction(worker, |tx| tx.publish_copy(&source, &copy, recipient))?;
        Ok(doc! {"ok":1.0})
    }
}

fn collection_uuid(spec: &Document) -> Result<[u8; 16]> {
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

impl Session {
    /// Consume the catalog cursor on a verified connection while the
    /// placement gate excludes routed writes. Hold no storage lock here.
    fn database_collections(&mut self, db: &str, batch: i32) -> Result<PeerCollections> {
        let mut result = PeerCollections::new();
        let ns = format!("{db}.$cmd.listCollections");
        let mut request = doc! {"listCollections":1,"cursor":{"batchSize":batch},"$db":db};
        let mut field = "firstBatch";
        loop {
            let reply = self.checked(&request)?;
            let cursor = reply.get_document("cursor").map_err(|_| invalid())?;
            if cursor.get_str("ns") != Ok(ns.as_str()) {
                return Err(invalid());
            }
            let rows = cursor.get_array(field).map_err(|_| invalid())?;
            for entry in rows {
                let spec = entry.as_document().ok_or_else(invalid)?;
                let name = spec.get_str("name").map_err(|_| invalid())?;
                if result
                    .insert(name.to_owned(), collection_uuid(spec)?)
                    .is_some()
                {
                    return Err(invalid());
                }
            }
            let id = cursor.get_i64("id").map_err(|_| invalid())?;
            if id == 0 {
                return Ok(result);
            }
            if rows.is_empty() {
                return Err(invalid());
            }
            field = "nextBatch";
            request =
                doc! {"getMore":id,"collection":"$cmd.listCollections","batchSize":batch,"$db":db};
        }
    }

    fn identity(&mut self, db: &str, coll: &str) -> Result<Option<Uuid>> {
        let reply =
            self.checked(&doc! {"listCollections":1,"filter":{"name":coll},"cursor":{},"$db":db})?;
        let rows = first_batch(&reply)?;
        match rows {
            [] => Ok(None),
            [Bson::Document(spec)] if spec.get_str("name") == Ok(coll) => {
                Ok(Some(Uuid::from_bytes(collection_uuid(spec)?)))
            }
            _ => Err(invalid()),
        }
    }

    fn vacant(&mut self, s: &Source<'_>) -> Result<()> {
        if self.identity(s.db, s.coll)?.is_some() {
            return Err(Error::new(
                48,
                "NamespaceExists",
                "Destination already exists",
            ));
        }
        Ok(())
    }

    fn verify_rows(&mut self, db: &str, coll: &str, copy: &Copy) -> Result<()> {
        let reply = self.checked(&doc! {"find":coll,"batchSize":257,"$db":db})?;
        let actual = first_batch(&reply)?;
        if actual.len() != copy.rows.len() {
            return Err(invalid());
        }
        for (doc, expected) in actual.iter().zip(&copy.rows) {
            if codec::encode(doc.as_document().ok_or_else(invalid)?)? != *expected {
                return Err(invalid());
            }
        }
        Ok(())
    }

    pub(super) fn replicate(&mut self, s: &Source<'_>, copy: &Copy) -> Result<Uuid> {
        self.vacant(s)?;
        let db = s.db;
        let stage = format!("makoTransfer_{}", Uuid::new());
        self.checked(&doc! {"create":&stage,"$db":db})?;
        let uuid = self.identity(db, &stage)?.ok_or_else(invalid)?;
        let result = (|| {
            if !copy.rows.is_empty() {
                let rows = copy
                    .rows
                    .iter()
                    .map(|row| codec::decode(row).map(Bson::Document))
                    .collect::<Result<Vec<_>>>()?;
                let reply =
                    self.checked(&doc! {"insert":&stage,"documents":rows,"ordered":true,"$db":db})?;
                if reply.contains_key("writeErrors")
                    || reply.contains_key("writeConcernError")
                    || reply
                        .get_i32("n")
                        .map(i64::from)
                        .or_else(|_| reply.get_i64("n"))
                        != Ok(copy.rows.len() as i64)
                {
                    return Err(failed("Incomplete collection copy"));
                }
            }
            self.verify_rows(db, &stage, copy)?;
            self.checked(&doc!{"renameCollection":format!("{db}.{stage}"),"to":format!("{db}.{}",s.coll),"dropTarget":false,"$db":"admin"})?;
            self.checked(&doc! {"fsync":1,"$db":"admin"})?;
            if self.identity(db, s.coll)? != Some(uuid) {
                return Err(invalid());
            }
            self.verify_rows(db, s.coll, copy)?;
            Ok(uuid)
        })();
        // Only the unique staging namespace belongs to this attempt.
        // An uncertain published destination is left for explicit recovery.
        if result.is_err() && matches!(self.identity(db,&stage),Ok(Some(id)) if id==uuid) {
            let _ = self.checked(&doc! {"drop":stage,"$db":db});
        }
        result
    }
}

fn first_batch(reply: &Document) -> Result<&[Bson]> {
    let cursor = reply.get_document("cursor").map_err(|_| invalid())?;
    if cursor.get_i64("id") != Ok(0) {
        return Err(invalid());
    }
    Ok(cursor.get_array("firstBatch").map_err(|_| invalid())?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Context, Engine};
    use std::net::TcpListener;

    #[test]
    fn short_shared_reads_and_move_admission_wait_for_each_other() {
        let peer = Peer::parse("data/localhost:27019", false).unwrap();
        let mut observer = Some(peer.changes.read().unwrap());
        let mut exclusive = Some(
            acquire(|| {
                let result = peer.changes.try_write();
                if observer.is_some() {
                    assert!(matches!(result, Err(std::sync::TryLockError::WouldBlock)));
                    drop(observer.take());
                }
                result
            })
            .unwrap(),
        );
        let _next = acquire(|| {
            let result = peer.changes.try_read();
            if exclusive.is_some() {
                assert!(matches!(result, Err(std::sync::TryLockError::WouldBlock)));
                drop(exclusive.take());
            }
            result
        })
        .unwrap();
        assert!(observer.is_none() && exclusive.is_none());
    }

    #[test]
    fn cancellation_and_publication_have_one_winner() {
        let peer = Peer::parse("data/localhost:27019", false).unwrap();
        std::thread::scope(|scope| {
            let lease = peer.transfer.register("db.a").unwrap();
            assert!(peer.transfer.register("db.b").is_err());
            assert!(!peer.abort_move("db.b").unwrap());
            let waiter = scope.spawn(|| peer.abort_move("db.a"));
            assert_eq!(
                peer.transfer
                    .wait(Instant::now() + Duration::from_secs(2))
                    .unwrap_err()
                    .code,
                341
            );
            assert!(peer.transfer.start_publish().is_err());
            drop(lease);
            assert!(waiter.join().unwrap().unwrap());
            let _next = peer.transfer.register("db.a").unwrap();
            peer.transfer.start_publish().unwrap();
            assert_eq!(peer.abort_move("db.a").unwrap_err().code, 117);
        });
        assert!(!peer.transfer.active().unwrap());
    }

    // Exercise the real memory member and OP_MSG path independently of
    // the timer. No external deployment or recorded reply is involved.
    #[test]
    fn recipient_checks_bytes_and_refuses_an_existing_destination() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let member = std::thread::spawn(move || {
            let mut ctx = Context::new(Engine::new(Store::in_memory().unwrap())).unwrap();
            let (mut socket, _) = listener.accept().unwrap();
            let mut id = 0;
            while let Some(request) = wire::read_request(&mut socket).unwrap() {
                id += 1;
                let reply = ctx.execute(&request.command, 1);
                wire::write_response(&mut socket, &request, id, &reply).unwrap();
            }
        });
        let s = Source {
            db: "moving",
            coll: "docs",
            peer: "",
            owner: "data",
        };
        let mut session = Session::open(address).unwrap();
        assert!(session.database_collections(s.db, 1).unwrap().is_empty());
        let mut copy = Copy {
            uuid: Uuid::new(),
            rows: vec![
                codec::encode(&doc! {"_id":2_i64,"v":[1,2]}).unwrap(),
                codec::encode(&doc! {"_id":1,"name":"last"}).unwrap(),
            ],
        };
        let uuid = session.replicate(&s, &copy).unwrap();
        assert_eq!(session.identity(s.db, s.coll).unwrap(), Some(uuid));
        assert_eq!(session.replicate(&s, &copy).unwrap_err().code, 48);
        session
            .checked(&doc! {"create":"second","$db":s.db})
            .unwrap();
        let other = session.identity(s.db, "second").unwrap().unwrap();
        let catalog = session.database_collections(s.db, 1).unwrap();
        assert_eq!(catalog.len(), 2);
        assert_eq!(catalog[s.coll], uuid.bytes());
        assert_eq!(catalog["second"], other.bytes());
        copy.rows[0] = codec::encode(&doc! {"_id":2,"v":[1,2]}).unwrap();
        assert!(session.verify_rows(s.db, s.coll, &copy).is_err());
        drop(session);
        member.join().unwrap();
    }
}
