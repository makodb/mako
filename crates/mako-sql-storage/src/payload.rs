//! Bounded KV values for external ordering keys and record payloads.
//!
//! Kinds 1/2 retain the raw representation used by tree format 2. A chunked
//! payload instead has a kind 3/4 descriptor, version byte and big-endian u64
//! length, and children at that same key plus a big-endian u32 chunk index.
//! Only tree format 3 permits these objects. Promotion is transactional and
//! makes older readers reject the affected tree instead of misreading it.
use crate::codec::{MAX_RECORD_BYTES, ROOT};
use crate::database::Root;
use crate::{Error, Id, Read, Result, Write};

pub(crate) const CHUNK_BYTES: usize = 64 * 1024;
const LEGACY_BYTES: usize = 1024 * 1024;

pub(crate) fn valid_object_key(suffix: &[u8]) -> bool {
    matches!(suffix.first(), Some(0..=2)) && suffix.len() == 33
        || matches!(suffix.first(), Some(3 | 4))
            && matches!(suffix.len(), 33 | 37)
            && suffix[1..33] != ROOT
}

fn descriptor<E>(bytes: &[u8]) -> Result<usize, E> {
    if bytes.len() != 9 || bytes[0] != 1 {
        return Err(Error::Corrupt("payload descriptor"));
    }
    let length = u64::from_be_bytes(bytes[1..].try_into().expect("checked length"));
    if length <= CHUNK_BYTES as u64 || length > MAX_RECORD_BYTES as u64 {
        return Err(Error::Corrupt("chunked payload length"));
    }
    Ok(length as usize)
}

fn missing<E>(kind: u8) -> Error<E> {
    Error::Corrupt(if kind == 1 {
        "missing ordering key"
    } else {
        "missing record value"
    })
}

fn chunk_key(base: &[u8], index: usize) -> Vec<u8> {
    let mut key = base.to_vec();
    // MAX_RECORD_BYTES bounds the index well below u32::MAX.
    key.extend((index as u32).to_be_bytes());
    key
}

fn chunk<S: Read>(s: &mut S, key: &[u8], length: usize) -> Result<Vec<u8>, S::Error> {
    let bytes = s
        .get(key)
        .map_err(Error::Backend)?
        .ok_or(Error::Corrupt("missing payload chunk"))?;
    if bytes.len() != length {
        return Err(Error::Corrupt("payload chunk length"));
    }
    Ok(bytes)
}

impl Root {
    pub(crate) fn payload<S: Read>(
        &self,
        s: &mut S,
        kind: u8,
        id: Id,
        mut object: impl FnMut(Vec<u8>) -> Result<(), S::Error>,
    ) -> Result<Vec<u8>, S::Error> {
        let direct = self.object(kind, id);
        if let Some(bytes) = s.get(&direct).map_err(Error::Backend)? {
            if bytes.len() > LEGACY_BYTES {
                return Err(Error::Corrupt("direct payload length"));
            }
            object(direct)?;
            return Ok(bytes);
        }
        if self.format < 3 {
            return Err(missing(kind));
        }
        let base = self.object(kind + 2, id);
        let bytes = s.get(&base).map_err(Error::Backend)?.ok_or(missing(kind))?;
        let length = descriptor(&bytes)?;
        object(base.clone())?;
        let mut value = Vec::new();
        value
            .try_reserve_exact(length)
            .map_err(|_| Error::OutOfMemory)?;
        for index in 0..length.div_ceil(CHUNK_BYTES) {
            let key = chunk_key(&base, index);
            let bytes = chunk(s, &key, (length - index * CHUNK_BYTES).min(CHUNK_BYTES))?;
            object(key)?;
            value.extend_from_slice(&bytes);
        }
        Ok(value)
    }

    fn chunk_length<S: Read>(&self, s: &mut S, base: &[u8]) -> Result<Option<usize>, S::Error> {
        let Some(bytes) = s.get(base).map_err(Error::Backend)? else {
            return Ok(None);
        };
        if self.format < 3 {
            return Err(Error::Corrupt("chunked payload tree format"));
        }
        descriptor(&bytes).map(Some)
    }

    fn promote<S: Write>(&self, s: &mut S) -> Result<(), S::Error> {
        let mut current = self.tree.load(s)?;
        if current.generation != self.generation {
            return Err(Error::Corrupt("payload generation changed"));
        }
        if current.format < 3 {
            current.format = 3;
            current.store_metadata(s)?;
        }
        Ok(())
    }

    /// Only for the first write of this kind under a newly allocated ID.
    /// Neither a direct object nor a chunk descriptor can exist yet.
    pub(crate) fn insert_payload<S: Write>(
        &self,
        s: &mut S,
        kind: u8,
        id: Id,
        value: &[u8],
    ) -> Result<(), S::Error> {
        if value.len() > CHUNK_BYTES {
            return self.put_payload(s, kind, id, value);
        }
        self.resize_bytes(s, 0, value.len())?;
        s.put(&self.object(kind, id), value).map_err(Error::Backend)
    }

    pub(crate) fn put_payload<S: Write>(
        &self,
        s: &mut S,
        kind: u8,
        id: Id,
        value: &[u8],
    ) -> Result<(), S::Error> {
        let base = self.object(kind + 2, id);
        let old = self.chunk_length(s, &base)?;
        // Validate existing chunks before overwriting them. A failed update
        // must not turn a missing or truncated old payload into apparent health.
        if let Some(length) = old {
            for index in 0..length.div_ceil(CHUNK_BYTES) {
                chunk(
                    s,
                    &chunk_key(&base, index),
                    (length - index * CHUNK_BYTES).min(CHUNK_BYTES),
                )?;
            }
        }
        let count = if value.len() > CHUNK_BYTES {
            self.promote(s)?;
            for (index, bytes) in value.chunks(CHUNK_BYTES).enumerate() {
                self.put_bytes(s, &chunk_key(&base, index), bytes)?;
            }
            let mut descriptor = vec![1];
            descriptor.extend((value.len() as u64).to_be_bytes());
            self.put_bytes(s, &base, &descriptor)?;
            self.delete_object(s, kind, id)?;
            value.len().div_ceil(CHUNK_BYTES)
        } else {
            self.put_object(s, kind, id, value)?;
            self.delete_bytes(s, &base)?;
            0
        };
        for index in count..old.unwrap_or(0).div_ceil(CHUNK_BYTES) {
            self.delete_bytes(s, &chunk_key(&base, index))?;
        }
        Ok(())
    }

    pub(crate) fn delete_payload<S: Write>(
        &self,
        s: &mut S,
        kind: u8,
        id: Id,
    ) -> Result<(), S::Error> {
        let base = self.object(kind + 2, id);
        if let Some(length) = self.chunk_length(s, &base)? {
            if s.get(&self.object(kind, id))
                .map_err(Error::Backend)?
                .is_some()
            {
                return Err(Error::Corrupt("duplicate payload representations"));
            }
            for index in 0..length.div_ceil(CHUNK_BYTES) {
                let key = chunk_key(&base, index);
                chunk(s, &key, (length - index * CHUNK_BYTES).min(CHUNK_BYTES))?;
                self.delete_bytes(s, &key)?;
            }
            self.delete_bytes(s, &base)
        } else {
            if s.get(&self.object(kind, id))
                .map_err(Error::Backend)?
                .is_none()
            {
                return Err(missing(kind));
            }
            self.delete_object(s, kind, id)
        }
    }
}
