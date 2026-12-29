use crate::{Membership, Position};
use bincode::Options;
use raft_core::{InboundBatch, RaftEntry};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub(crate) const RPC: i32 = 0x4d52_4801;
// Below SRPC's 64 MiB payload ceiling, including its own framing.
pub(crate) const FRAME_LIMIT: u64 = (64 << 20) - (64 << 10);

// Limits on one AppendEntries, for voters and learners. A replica that is
// behind gets as many entries as fit. One that keeps up gets new entries as
// they arrive. A single larger command still travels by itself.
pub(crate) const BATCH_ENTRIES: u64 = 4096;
pub(crate) const BATCH_BYTES: u64 = 4 << 20;
// The send proof needs a positive entry limit, and a full batch must fit in one
// frame. Each entry adds its term, variant and length, and the header is small.
const _: () = assert!(BATCH_ENTRIES > 0 && BATCH_BYTES + 32 * BATCH_ENTRIES + 1024 < FRAME_LIMIT);
// The core batches only entries carrying this flag (`is_tpc_commit` there).
// Every command here has one codec, so all of them may share a batch.
pub(crate) const BATCHABLE: bool = true;

// Recipient, prefix receipts, transfer IDs and append acknowledgements share
// one wire version. Durability must also agree, independently of the version.
pub(crate) const VERSION: u32 = 9;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum Command {
    Noop,
    Data(#[serde(with = "arc_bytes")] Arc<[u8]>),
    Membership(Membership),
}
// Preserve the Vec/slice bincode layout but copy the byte span in bulk.
mod arc_bytes {
    use super::*;
    pub fn serialize<S: serde::Serializer>(bytes: &Arc<[u8]>, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(bytes)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Arc<[u8]>, D::Error> {
        serde_bytes::ByteBuf::deserialize(deserializer).map(|bytes| Arc::from(bytes.into_vec()))
    }
}
/// The bytes ordered by the host, before projecting membership and elections
/// to no-ops. The tags are the persistent CommandCodec tags.
#[derive(Clone, Copy)]
pub struct OrderedEntry<'a> {
    tag: u8,
    payload: &'a [u8],
}
impl<'a> OrderedEntry<'a> {
    pub fn local(data: Option<&'a [u8]>) -> Self {
        match data {
            Some(payload) => Self { tag: 1, payload },
            None => Self {
                tag: 0,
                payload: &[],
            },
        }
    }

    pub(crate) fn decode(bytes: &'a [u8]) -> Result<Self, String> {
        if let Some((&2, payload)) = bytes.split_first() {
            let _: Membership = decode(payload)?;
            Ok(Self { tag: 2, payload })
        } else {
            Ok(Self::local(raft_store::journal::decode_command(bytes)?))
        }
    }

    pub fn data(self) -> Option<&'a [u8]> {
        (self.tag == 1).then_some(self.payload)
    }

    /// Hash the shared position and exact tagged bytes, including any routing
    /// envelope. Controls also commit to their predecessor so identical
    /// elections cannot hide an earlier write, even across a trimmed cut.
    pub fn fingerprint(self, position: Position, previous: [u8; 32]) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(position.index.to_be_bytes());
        hash.update(position.term.to_be_bytes());
        hash.update([self.tag]);
        hash.update(self.payload);
        if self.data().is_none() {
            hash.update(previous);
        }
        hash.finalize().into()
    }
}

impl Command {
    pub fn apply(
        &self,
        machine: &dyn crate::StateMachine,
        p: Position,
    ) -> Result<(), crate::HostError> {
        let encoded;
        let entry = match self {
            Self::Membership(m) => {
                encoded = encode(m).map_err(crate::HostError::Corruption)?;
                OrderedEntry {
                    tag: 2,
                    payload: &encoded,
                }
            }
            _ => OrderedEntry::local(self.data()),
        };
        machine.apply_ordered(p, entry)
    }
    pub fn data(&self) -> Option<&[u8]> {
        match self {
            Self::Data(bytes) => Some(bytes),
            _ => None,
        }
    }
    pub fn size(&self) -> u64 {
        match self {
            Self::Noop => 0,
            Self::Data(bytes) => bytes.len() as u64,
            Self::Membership(m) => encode(m).expect("bounded membership").len() as u64,
        }
    }

    pub fn entry(&self, term: u64) -> RaftEntry<Self> {
        // `has_value` describes an existing log entry, including internal no-ops.
        RaftEntry::new(term as i64, self.clone(), true, BATCHABLE, 0, self.size())
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Batch(pub Vec<(u64, Command)>);
impl Batch {
    /// Protocol bound, independent of this replica's proposal policy.
    pub fn valid_entries(&self) -> bool {
        self.0.iter().all(|(term, command)| {
            *term > 0
                && *term < raft_core::RAFT_INDEX_LIMIT
                && command
                    .data()
                    .is_none_or(|b| b.len() <= crate::MAX_COMMAND_BYTES)
        })
    }

    /// The commands of one core send in log order, each with its own term.
    pub fn of(commands: Vec<Command>, terms: &[i64], entry_term: u64) -> Self {
        Self(
            commands
                .into_iter()
                .enumerate()
                .map(|(i, c)| (terms.get(i).map_or(entry_term, |t| *t as u64), c))
                .collect(),
        )
    }
}
impl InboundBatch<Command> for Batch {
    fn decode_terms(&self, previous: u64, terms: &mut Vec<i64>) -> bool {
        terms.clear();
        if previous.saturating_add(self.0.len() as u64) >= raft_core::RAFT_INDEX_LIMIT {
            return false;
        }
        for (term, _) in &self.0 {
            if *term == 0 || *term >= raft_core::RAFT_INDEX_LIMIT {
                return false;
            }
            terms.push(*term as i64);
        }
        true
    }
    fn entry_at(&self, k: u64) -> RaftEntry<Command> {
        self.0[k as usize].1.entry(self.0[k as usize].0)
    }
}
#[derive(Serialize, Deserialize)]
pub(crate) struct Envelope {
    pub version: u32,
    pub sync_writes: bool,
    pub group: u64,
    pub initial_state: [u8; 32],
    pub sender: u16,
    pub recipient: u16,
    pub membership_index: u64,
    pub request: Request,
}
#[derive(Serialize, Deserialize)]
pub(crate) enum Request {
    Vote {
        term: u64,
        last: Position,
    },
    Append {
        term: u64,
        previous: Position,
        fingerprint: Option<[u8; 32]>,
        commit: u64,
        batch: Batch,
    },
    SnapshotBegin {
        term: u64,
        transfer: u64,
        position: Position,
        // File integrity and log agreement are distinct checks.
        digest: [u8; 32],
        fingerprint: Option<[u8; 32]>,
    },
    SnapshotChunk {
        term: u64,
        transfer: u64,
        position: Position,
        file: String,
        offset: u64,
        // Bulk byte-buffer encoding avoids visiting every payload byte in
        // bincode's sizing, writing and reading passes. The wire bytes match
        // the original Vec<u8> encoding exactly.
        #[serde(with = "serde_bytes")]
        bytes: Vec<u8>,
        last: bool,
    },
    SnapshotFinish {
        term: u64,
        transfer: u64,
        position: Position,
    },
    SnapshotContact {
        term: u64,
        position: Position,
    },
    Inspect,
}
#[derive(Serialize, Deserialize, Debug)]
pub(crate) enum Response {
    Vote {
        term: u64,
        granted: bool,
    },
    Append {
        term: u64,
        accepted: bool,
        last: u64,
        // Only a probe below our retained boundary needs this hint.
        compacted: Option<Position>,
        // Matches the request's exact committed membership generation.
        installed: bool,
    },
    Snapshot {
        term: u64,
        accepted: bool,
    },
    /// Begin only. The receiver already applied and checked the offered prefix.
    SnapshotCurrent {
        term: u64,
    },
    Error(String),
    Status(crate::PeerStatus),
    NeedsSnapshot,
}
pub(crate) fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, String> {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(FRAME_LIMIT)
        .serialize(value)
        .map_err(|e| e.to_string())
}
pub(crate) fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(FRAME_LIMIT)
        .reject_trailing_bytes()
        .deserialize(bytes)
        .map_err(|e| e.to_string())
}
pub(crate) struct CommandCodec;
impl raft_store::Codec<Command> for CommandCodec {
    fn encode(&self, command: &Command, out: &mut Vec<u8>) {
        match command {
            Command::Noop => out.push(0),
            Command::Data(bytes) => {
                out.push(1);
                out.extend_from_slice(bytes);
            }
            Command::Membership(m) => {
                out.push(2);
                out.extend_from_slice(&encode(m).expect("bounded membership"));
            }
        }
    }
    fn decode(&self, bytes: &[u8]) -> Result<Command, String> {
        raft_store::journal::validate_command(bytes)?;
        match bytes.split_first() {
            Some((0, [])) => Ok(Command::Noop),
            Some((1, rest)) => Ok(Command::Data(Arc::from(rest))),
            Some((2, rest)) => Ok(Command::Membership(decode(rest)?)),
            _ => Err("invalid host command record".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inbound_terms_are_positive_and_batches_end_strictly_below_the_index_limit() {
        let limit = raft_core::RAFT_INDEX_LIMIT;
        let mut terms = Vec::new();
        let batch = |term| Batch(vec![(1, Command::Noop), (term, Command::Noop)]);
        assert!(batch(limit - 1).decode_terms(limit - 3, &mut terms));
        assert_eq!(terms, [1, (limit - 1) as i64]);
        assert!(!batch(0).decode_terms(1, &mut terms));
        assert!(!batch(limit).decode_terms(1, &mut terms));
        for previous in [limit - 2, limit, u64::MAX] {
            assert!(!batch(1).decode_terms(previous, &mut terms));
        }
        assert!(Batch(vec![]).decode_terms(limit - 1, &mut terms));
        assert!(terms.is_empty());
        assert!(!Batch(vec![]).decode_terms(limit, &mut terms));
    }
    #[test]
    fn maximum_application_command_fits_frame_and_preserves_slice_encoding() {
        #[derive(Serialize)]
        enum Plain { Noop, Data(Vec<u8>) }
        assert_eq!(encode(&Plain::Noop).unwrap(), encode(&Command::Noop).unwrap());
        let small = vec![0, 255, 7];
        assert_eq!(encode(&Plain::Data(small.clone())).unwrap(),
            encode(&Command::Data(Arc::from(small))).unwrap());
        let bytes = vec![7; crate::MAX_COMMAND_BYTES];
        let encoded = encode(&Command::Data(Arc::from(bytes.clone()))).unwrap();
        assert!(encoded.len() < FRAME_LIMIT as usize);
        let decoded: Command = decode(&encoded).unwrap();
        assert_eq!(decoded.data().unwrap(), bytes);
        assert!(Batch(vec![(1, decoded)]).valid_entries());
        assert!(raft_store::journal::decode_command(&raft_store::journal::encode_command(Some(&bytes))).is_ok());
        let oversized = vec![0; crate::MAX_COMMAND_BYTES + 2];
        assert!(raft_store::journal::decode_command(&oversized).is_err());
        let one_over = Command::Data(Arc::from(&oversized[1..]));
        assert!(!Batch(vec![(1, one_over)]).valid_entries());
    }
    #[test]
    fn positions_above_u32_survive_wire_and_core_restore() {
        let position = Position {
            index: (1u64 << 45) + 11,
            term: (1u64 << 40) + 7,
        };
        let request = Envelope {
            version: VERSION,
            sync_writes: true,
            group: (1u64 << 55) + 9,
            initial_state: [0; 32],
            sender: 17,
            recipient: 18,
            membership_index: position.index,
            request: Request::Append {
                term: position.term,
                previous: position,
                fingerprint: Some([7; 32]),
                commit: position.index,
                batch: Batch(Vec::new()),
            },
        };
        let decoded: Envelope = decode(&encode(&request).unwrap()).unwrap();
        assert_eq!(decoded.version, VERSION);
        assert!(decoded.sync_writes);
        assert_eq!((decoded.sender, decoded.recipient), (17, 18));
        assert_eq!(decoded.group, (1u64 << 55) + 9);
        assert_eq!(decoded.membership_index, position.index);
        match decoded.request {
            Request::Append {
                term,
                previous,
                fingerprint,
                commit,
                ..
            } => {
                assert_eq!(term, position.term);
                assert_eq!(previous, position);
                assert_eq!(fingerprint, Some([7; 32]));
                assert_eq!(commit, position.index);
            }
            _ => panic!("wrong wire variant"),
        }
        let mut core = raft_core::RaftCore::<Command>::new();
        core.step::<Batch>(
            raft_core::Event::SetIdentity {
                loc_id: 0,
                site_id: 17,
                partition_id: 0,
            },
            &mut raft_core::CoreOutput::new(),
        );
        core.step::<Batch>(
            raft_core::Event::Configure { members: &[17] },
            &mut raft_core::CoreOutput::new(),
        );
        assert!(core
            .step::<Batch>(
                raft_core::Event::Restore {
                    term: position.term,
                    vote: u16::MAX,
                    commit: position.index,
                    d: 1,
                    snap_index: position.index,
                    snap_term: position.term as i64,
                    entries_rev: Vec::new()
                },
                &mut raft_core::CoreOutput::new()
            )
            .into_restored());
        assert_eq!(core.raft_log_.last_index(), position.index);
        assert_eq!(core.current_term_, position.term);
    }
    #[test]
    fn snapshot_bulk_bytes_preserve_wire_encoding_and_chunk_contents() {
        let position = Position {
            index: 1u64 << 42,
            term: 19,
        };
        let bytes = (0..256 * 1024).map(|i| (i % 251) as u8).collect::<Vec<_>>();
        let fields = encode(&(
            23u64,
            71u64,
            position,
            "checkpoint/data",
            1u64 << 35,
            &bytes,
            true,
        ))
        .unwrap();
        let request = Request::SnapshotChunk {
            term: 23,
            transfer: 71,
            position,
            file: "checkpoint/data".into(),
            offset: 1u64 << 35,
            bytes: bytes.clone(),
            last: true,
        };
        let encoded = encode(&request).unwrap();
        // Fixed-width enum tag precedes the fields; bulk bytes retain the
        // original sequence length prefix followed by the identical payload.
        assert_eq!(&encoded[..4], &3u32.to_le_bytes());
        assert_eq!(&encoded[4..], fields);
        match decode::<Request>(&encoded).unwrap() {
            Request::SnapshotChunk {
                term,
                transfer,
                position: decoded,
                file,
                offset,
                bytes: received,
                last,
            } => {
                assert_eq!(term, 23);
                assert_eq!(transfer, 71);
                assert_eq!(decoded, position);
                assert_eq!(file, "checkpoint/data");
                assert_eq!(offset, 1u64 << 35);
                assert_eq!(received, bytes);
                assert!(last);
            }
            _ => panic!("wrong wire variant"),
        }
    }
    #[test]
    fn noops_and_empty_commands_have_distinct_durable_encodings() {
        use raft_store::Codec;
        let mut noop = Vec::new();
        let mut user = Vec::new();
        CommandCodec.encode(&Command::Noop, &mut noop);
        CommandCodec.encode(&Command::Data(Arc::from([])), &mut user);
        assert_ne!(noop, user);
        assert!(matches!(CommandCodec.decode(&noop).unwrap(), Command::Noop));
        assert_eq!(CommandCodec.decode(&user).unwrap().data().unwrap().len(), 0);
        assert!(CommandCodec.decode(&[0, 1]).is_err());
    }
}
