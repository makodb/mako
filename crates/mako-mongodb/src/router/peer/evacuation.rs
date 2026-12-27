//! Bounded range evacuation within a startup-approved pair. The recipient
//! confirms each proposed image with the live donor over a separate verified
//! connection. No command alone can authorize writes or read another image.
use super::*;
use crate::storage::routing::evacuation::Image;
use bson::Uuid;

const COMMAND: &str = "_makoRangeCopy";

#[derive(Default)]
pub(super) struct Offers {
    pending: Mutex<Option<(Uuid, Vec<u8>)>>,
}

struct Offer<'a> {
    owner: &'a Offers,
    id: Uuid,
}

impl Offer<'_> {
    fn require_confirmation(&self) -> Result<()> {
        if self.owner.pending.lock().map_err(|_| conflict())?.is_some() {
            return Err(conflict());
        }
        Ok(())
    }
}

impl Drop for Offer<'_> {
    fn drop(&mut self) {
        let mut pending = self.owner.pending.lock().unwrap_or_else(|e| e.into_inner());
        if pending.as_ref().is_some_and(|(id, _)| id == &self.id) {
            pending.take();
        }
    }
}

impl Offers {
    fn begin(&self, image: &Document) -> Result<Offer<'_>> {
        let mut pending = self.pending.lock().map_err(|_| conflict())?;
        if pending.is_some() {
            return Err(conflict());
        }
        let id = Uuid::new();
        *pending = Some((id, codec::encode(image)?));
        Ok(Offer { owner: self, id })
    }

    fn confirm(&self, id: Uuid, image: &Document) -> Result<()> {
        let mut pending = self.pending.lock().map_err(|_| conflict())?;
        let (token, bytes) = pending.as_ref().ok_or_else(conflict)?;
        if *token != id || *bytes != codec::encode(image)? {
            return Err(conflict());
        }
        pending.take();
        Ok(())
    }
}

impl Session {
    fn copy_range(&mut self, operation: &str, id: Uuid, image: &Document) -> Result<()> {
        let reply =
            self.checked(&doc! {COMMAND:operation,"ticket":id,"image":image,"$db":"admin"})?;
        if reply.get("ticket") != Some(&Bson::from(id)) {
            return Err(invalid());
        }
        Ok(())
    }
}

impl Peer {
    pub(super) fn copy_partition(&self, local: &str, image: &Document) -> Result<()> {
        let offer = self.offers.begin(image)?;
        self.connect(local)?
            .copy_range("receive", offer.id, image)?;
        offer.require_confirmation()
    }
}

pub(in crate::router) fn evacuate(
    node: &Node,
    store: &Store,
    worker: &mut Worker,
    local: &str,
) -> Result<()> {
    let Some(peer) = node.shard_peer.as_ref().filter(|p| !p.config) else {
        return Ok(());
    };
    // A busy cluster gets another chance next round. Acquire no storage
    // transaction or balancer mutex across the reciprocal peer operations.
    let _placement = match peer.changes.try_write() {
        Ok(guard) => guard,
        Err(std::sync::TryLockError::WouldBlock) => return Ok(()),
        Err(_) => return Err(conflict()),
    };
    if peer.transfer.active()? {
        return Ok(());
    }
    let Some(plan) = store.read_transaction(worker, |tx| tx.evacuation(local, &peer.address))?
    else {
        return Ok(());
    };
    node.check_writable_term()?;
    node.check_user_write()?;
    peer.copy_partition(local, &plan.image()?)?;
    node.check_writable_term()?;
    node.check_user_write()?;
    store.evacuation_write(worker, |tx| {
        tx.publish_evacuation(
            local,
            &peer.address,
            &plan,
            node.limits.orphan_delay_millis(),
        )
    })
}

pub(super) fn internal(
    node: &Node,
    store: &Store,
    worker: &mut Worker,
    name: &str,
    command: &Document,
) -> Option<Result<Document>> {
    let peer = node
        .shard_peer
        .as_ref()
        .filter(|_| !active() && name == COMMAND)?;
    Some((|| {
        if command.len() != 4 || command.get_str("$db") != Ok("admin") {
            return Err(invalid());
        }
        let id = Uuid::from_bytes(crate::session::uuid(
            "ticket",
            command.get("ticket").ok_or_else(invalid)?,
        )?);
        let body = command.get_document("image").map_err(|_| invalid())?;
        node.check_writable_term()?;
        match (peer.config, command.get_str(COMMAND)) {
            (false, Ok("confirm")) => peer.offers.confirm(id, body)?,
            (true, Ok("receive")) => {
                node.check_user_write()?;
                let image = Image::parse(body)?;
                let local = node.config_address()?.0;
                peer.connect(&local)?.copy_range("confirm", id, body)?;
                node.check_writable_term()?;
                node.check_user_write()?;
                store.evacuation_write(worker, |tx| tx.receive_evacuation(&image))?;
                store.sync_decision()?;
            }
            _ => return Err(invalid()),
        }
        Ok(doc! {"ok":1.0,"ticket":id})
    })())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_outstanding_image_can_be_confirmed_once() {
        let offers = Offers::default();
        let image = doc! {"documents":[{"_id":1,"v":2}]};
        let job = offers.begin(&image).unwrap();
        assert!(job.require_confirmation().is_err());
        assert!(offers.begin(&image).is_err());
        assert!(offers.confirm(Uuid::new(), &image).is_err());
        assert!(offers
            .confirm(job.id, &doc! {"documents":[{"_id":1,"v":3}]})
            .is_err());
        assert!(offers
            .confirm(job.id, &doc! {"documents":[{"v":2,"_id":1}]})
            .is_err());
        offers.confirm(job.id, &image).unwrap();
        job.require_confirmation().unwrap();
        assert!(offers.confirm(job.id, &image).is_err());
        let next = offers.begin(&image).unwrap();
        let id = next.id;
        drop(job);
        assert!(offers.begin(&image).is_err());
        drop(next);
        assert!(offers.confirm(id, &image).is_err());
    }
}
