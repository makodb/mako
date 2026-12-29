//! Fault injection at the peer worker, outside the group and application loops.
//! Only built by the protocol suite.
use crate::{wire::Request, Host, Position};
use parking_lot::Mutex;
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub enum ReplicationRpc {
    Append {
        previous: Position,
        commit: u64,
        entries: usize,
    },
    Begin(Position),
    Chunk(Position),
    Finish(Position),
}

type Callback = dyn Fn(u16, u64, ReplicationRpc, bool) -> bool + Send + Sync;

#[derive(Default, Clone)]
pub(crate) struct Hook(Arc<Mutex<Option<Arc<Callback>>>>);

impl Host {
    /// Query the voting table on the event loop while a peer RPC is paused.
    pub fn voter_match_index(&self, peer: u16) -> Option<u64> {
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        self.shared
            .tx
            .try_send(crate::runtime::Message::VoterMatch(peer, send))
            .ok()?;
        receive
            .recv_timeout(std::time::Duration::from_secs(5))
            .ok()?
    }

    /// Inspect, pause, or lose an outgoing request or its reply. Arguments are
    /// peer, membership generation, RPC, and whether this is the reply.
    pub fn set_replication_hook(
        &self,
        f: impl Fn(u16, u64, ReplicationRpc, bool) -> bool + Send + Sync + 'static,
    ) {
        *self.shared.isolation.hook.0.lock() = Some(Arc::new(f));
    }
}

impl Hook {
    pub(crate) fn observe(
        &self,
        peer: u16,
        generation: u64,
        request: &Request,
    ) -> impl Fn(bool) -> Result<(), String> {
        let rpc = match request {
            Request::Append {
                previous,
                commit,
                batch,
                ..
            } => Some(ReplicationRpc::Append {
                previous: *previous,
                commit: *commit,
                entries: batch.0.len(),
            }),
            Request::SnapshotBegin { position, .. } => Some(ReplicationRpc::Begin(*position)),
            Request::SnapshotChunk { position, .. } => Some(ReplicationRpc::Chunk(*position)),
            Request::SnapshotFinish { position, .. } => Some(ReplicationRpc::Finish(*position)),
            _ => None,
        };
        let hook = self.0.lock().clone();
        move |reply| {
            if let (Some(rpc), Some(callback)) = (rpc, hook.as_ref()) {
                if !callback(peer, generation, rpc, reply) {
                    return Err("replication timeout injected by test".into());
                }
            }
            Ok(())
        }
    }
}
