use crate::{Error, Id, Result};
use std::collections::BTreeSet;

pub(crate) const DEGREE: usize = 8;
pub(crate) const MAX_ENTRIES: usize = 2 * DEGREE - 1;
pub(crate) const INLINE: usize = 64;
pub(crate) const ROOT: Id = [0; 32];
pub(crate) const MAX_DEPTH: usize = 64;
// Match the pinned SQL frontend's hard length limit. Physical values are
// chunked; the caller's transaction and allocation budgets still apply.
pub const MAX_RECORD_BYTES: usize = 1_000_000_000;

pub(crate) fn record_lengths<E>(key: usize, value: usize) -> crate::Result<(), E> {
    if key > MAX_RECORD_BYTES || value > MAX_RECORD_BYTES {
        Err(Error::Limit("record bytes"))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod length_tests {
    use super::*;
    #[test]
    fn record_lengths_match_the_sql_frontend_without_allocating_gigabytes() {
        assert_eq!(
            record_lengths::<()>(MAX_RECORD_BYTES, MAX_RECORD_BYTES),
            Ok(())
        );
        assert_eq!(
            record_lengths::<()>(MAX_RECORD_BYTES + 1, 0),
            Err(Error::Limit("record bytes"))
        );
        assert_eq!(
            record_lengths::<()>(0, usize::MAX),
            Err(Error::Limit("record bytes"))
        );
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub id: Id,
    pub inline: Option<Vec<u8>>,
}
impl Entry {
    pub fn new(id: Id, key: &[u8]) -> Self {
        Self {
            id,
            inline: (key.len() <= INLINE).then(|| key.to_vec()),
        }
    }
}

#[derive(Clone, Default, Debug)]
pub(crate) struct Node {
    pub entries: Vec<Entry>,
    pub children: Vec<Id>,
}
impl Node {
    pub fn leaf(&self) -> bool {
        self.children.is_empty()
    }
    pub fn encode<E>(&self) -> Result<Vec<u8>, E> {
        self.validate()?;
        let mut out = vec![1, u8::from(self.leaf()), self.entries.len() as u8];
        for e in &self.entries {
            out.extend(e.id);
            match &e.inline {
                Some(key) => {
                    out.push(key.len() as u8);
                    out.extend(key);
                }
                None => out.push(255),
            }
        }
        for id in &self.children {
            out.extend(id);
        }
        Ok(out)
    }
    fn validate<E>(&self) -> Result<(), E> {
        if self.entries.len() > MAX_ENTRIES
            || (!self.leaf() && self.children.len() != self.entries.len() + 1)
        {
            return Err(Error::Corrupt("node arity"));
        }
        let mut ids = BTreeSet::new();
        for id in self
            .entries
            .iter()
            .map(|e| &e.id)
            .chain(self.children.iter())
        {
            if *id == ROOT || !ids.insert(*id) {
                return Err(Error::Corrupt("node object identity"));
            }
        }
        if self
            .entries
            .iter()
            .any(|e| e.inline.as_ref().is_some_and(|key| key.len() > INLINE))
        {
            return Err(Error::Corrupt("inline key length"));
        }
        Ok(())
    }
    pub fn decode<E>(raw: &[u8]) -> Result<Self, E> {
        let mut input = Input(raw);
        if input.byte()? != 1 {
            return Err(Error::Corrupt("node version"));
        }
        let leaf = match input.byte()? {
            0 => false,
            1 => true,
            _ => return Err(Error::Corrupt("node type")),
        };
        let count = usize::from(input.byte()?);
        if count > MAX_ENTRIES {
            return Err(Error::Corrupt("node entry count"));
        }
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            let id = input.id()?;
            let length = input.byte()?;
            let inline = match length {
                255 => None,
                n if usize::from(n) <= INLINE => Some(input.take(usize::from(n))?.to_vec()),
                _ => return Err(Error::Corrupt("inline key length")),
            };
            entries.push(Entry { id, inline });
        }
        let mut children = Vec::new();
        if !leaf {
            for _ in 0..=count {
                children.push(input.id()?);
            }
        }
        input.end()?;
        let node = Self { entries, children };
        node.validate()?;
        Ok(node)
    }
}

pub(crate) struct Input<'a>(pub &'a [u8]);
impl<'a> Input<'a> {
    pub fn take<E>(&mut self, n: usize) -> Result<&'a [u8], E> {
        if n > self.0.len() {
            return Err(Error::Corrupt("truncated record"));
        }
        let (bytes, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(bytes)
    }
    pub fn byte<E>(&mut self) -> Result<u8, E> {
        Ok(self.take(1)?[0])
    }
    pub fn id<E>(&mut self) -> Result<Id, E> {
        Ok(self.take(32)?.try_into().expect("checked length"))
    }
    pub fn end<E>(self) -> Result<(), E> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(Error::Corrupt("trailing bytes"))
        }
    }
}
