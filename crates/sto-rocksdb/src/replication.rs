//! Durable, bounded transport of a single decided STO command over consecutive
//! Raft entries. Prefixes update the application position and the staging key
//! only. The terminal frame publishes the entire original command atomically.
//! A checkpoint of any prefix includes enough state to resume exactly there.
use crate::command::{digest, Decoder};
use crate::{Command, Error, Position, RequestId, Result, MAX_REPLICATED_BYTES};

const MAGIC: &[u8; 8] = b"STOSEG01";
const HEADER: usize = 8 + 24 + 32 + 4 + 4;
pub(super) const STAGING: &[u8] = &[0, 9];

/// Split encoded STO redo for one ordered proposer. Entries must be submitted
/// contiguously in one leadership term. Ordinary commands retain their format.
pub fn replication_frames(command: Vec<u8>, limit: usize) -> Result<Vec<Vec<u8>>> {
    if command.len() > MAX_REPLICATED_BYTES || command.len() < 32 {
        return Err(Error::InvalidCommand("invalid replication command length"));
    }
    if command.len() <= limit {
        return Ok(vec![command]);
    }
    if limit <= HEADER {
        return Err(Error::TooLarge);
    }
    let payload = limit - HEADER;
    if command.len().div_ceil(payload) > 1024 {
        return Err(Error::TooLarge);
    }
    let hash = digest(&command);
    let total = (command.len() as u32).to_be_bytes();
    let mut frames = Vec::with_capacity(command.len().div_ceil(payload));
    for (index, chunk) in command.chunks(payload).enumerate() {
        let mut frame = Vec::with_capacity(HEADER + chunk.len());
        frame.extend_from_slice(MAGIC);
        // Group and request identity from the ordinary STO command header.
        frame.extend_from_slice(&command[8..32]);
        frame.extend_from_slice(&hash);
        frame.extend_from_slice(&total);
        frame.extend_from_slice(&((index * payload) as u32).to_be_bytes());
        frame.extend_from_slice(chunk);
        frames.push(frame);
    }
    Ok(frames)
}

pub(super) struct Segment<'a> {
    pub(super) bytes: &'a [u8],
    pub(super) hash: [u8; 32],
    request: RequestId,
    pub(super) offset: usize,
    total: usize,
}

pub(super) enum Part {
    Prefix(Vec<u8>),
    Complete(Command),
}

impl<'a> Segment<'a> {
    pub(super) fn parse(group: u64, bytes: &'a [u8]) -> Result<Option<Self>> {
        let Some(header) = bytes.strip_prefix(MAGIC) else {
            return Ok(None);
        };
        let mut input = Decoder(header);
        if input.u64()? != group {
            return Err(Error::WrongGroup);
        }
        let request = RequestId {
            client: input.u64()?,
            sequence: input.u64()?,
        };
        let hash = input.take(32)?.try_into().unwrap();
        let total = input.u32()? as usize;
        let offset = input.u32()? as usize;
        if total > MAX_REPLICATED_BYTES
            || input.0.is_empty()
            || offset >= total
            || input.0.len() > total - offset
        {
            return Err(Error::InvalidCommand("invalid replication frame bounds"));
        }
        Ok(Some(Self {
            bytes,
            hash,
            request,
            offset,
            total,
        }))
    }

    pub(super) fn outcome(&self) -> Option<RequestId> {
        (self.bytes.len() - HEADER == self.total - self.offset).then_some(self.request)
    }

    pub(super) fn append(
        &self,
        at: Position,
        previous: Position,
        pending: Option<Vec<u8>>,
    ) -> Result<Part> {
        let payload = &self.bytes[HEADER..];
        let mut prefix = if self.offset == 0 {
            Vec::new()
        } else {
            let mut old = pending.ok_or(Error::InvalidCommand("missing replication prefix"))?;
            // The suffix binds the position, group, request, hash and total
            // length. Never join data across gaps or leadership terms.
            if previous.term != at.term
                || old.len() != self.offset + HEADER - 4
                || old[self.offset..self.offset + 8] != previous.index.to_be_bytes()
                || old[self.offset + 8..] != self.bytes[8..HEADER - 4]
            {
                return Err(Error::InvalidCommand("discontinuous replication prefix"));
            }
            old.truncate(self.offset);
            old
        };
        prefix.extend_from_slice(payload);
        if prefix.len() < self.total {
            prefix.extend_from_slice(&at.index.to_be_bytes());
            prefix.extend_from_slice(&self.bytes[8..HEADER - 4]);
            return Ok(Part::Prefix(prefix));
        }
        if digest(&prefix) != self.hash {
            return Err(Error::Corruption(
                "replication command digest mismatch".into(),
            ));
        }
        let command = Command::decode_with_limit(&prefix, MAX_REPLICATED_BYTES)?;
        if command.request != self.request || prefix.get(8..32) != self.bytes.get(8..32) {
            return Err(Error::InvalidCommand(
                "replication command identity mismatch",
            ));
        }
        Ok(Part::Complete(command))
    }
}
