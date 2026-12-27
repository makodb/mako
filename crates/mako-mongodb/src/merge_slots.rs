//! Byte-bounded retained merge state. Disk extents grow geometrically per slot
//! and are reused, so storage depends on peak slot sizes, not rows consumed.
use crate::error::{Error, Result};
use std::{
    cmp::Ordering,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    ops::Range,
};

enum Value {
    Memory(Box<[u8]>),
    Disk(usize),
}

impl Value {
    fn len(&self) -> usize {
        match self {
            Self::Memory(bytes) => bytes.len(),
            Self::Disk(length) => *length,
        }
    }
}

#[derive(Clone, Copy)]
struct Extent {
    offset: u64,
    capacity: usize,
}

#[derive(Default)]
struct Slot {
    value: Option<Value>,
    extent: Option<Extent>,
}

pub(crate) struct Slots {
    slots: Vec<Slot>,
    memory: usize,
    limit: usize,
    file: Option<File>,
    end: u64,
}

impl Slots {
    pub fn new(count: usize) -> Self {
        Self::with_limit(count, 8 * 1024 * 1024)
    }

    pub(crate) fn with_limit(count: usize, limit: usize) -> Self {
        Self {
            slots: (0..count).map(|_| Slot::default()).collect(),
            memory: 0,
            limit,
            file: None,
            end: 0,
        }
    }

    pub fn set(&mut self, slot: usize, bytes: Vec<u8>) -> Result<()> {
        self.retire(slot);
        if bytes.len() <= self.limit.saturating_sub(self.memory) {
            self.memory += bytes.len();
            self.slots[slot].value = Some(Value::Memory(bytes.into_boxed_slice()));
            return Ok(());
        }
        let extent = match self.slots[slot].extent {
            Some(extent) if extent.capacity >= bytes.len() => extent,
            _ => {
                let capacity = bytes
                    .len()
                    .max(4096)
                    .checked_next_power_of_two()
                    .ok_or_else(|| invalid("slot capacity overflow"))?;
                let extent = Extent {
                    offset: self.end,
                    capacity,
                };
                self.end = self
                    .end
                    .checked_add(u64::try_from(capacity).map_err(invalid)?)
                    .ok_or_else(|| invalid("slot offset overflow"))?;
                self.slots[slot].extent = Some(extent);
                extent
            }
        };
        if self.file.is_none() {
            self.file = Some(tempfile::tempfile().map_err(invalid)?);
        }
        let file = self.file.as_mut().unwrap();
        file.seek(SeekFrom::Start(extent.offset)).map_err(invalid)?;
        file.write_all(&bytes).map_err(invalid)?;
        self.slots[slot].value = Some(Value::Disk(bytes.len()));
        Ok(())
    }

    pub fn get(&mut self, slot: usize) -> Result<Option<Vec<u8>>> {
        let Some(value) = &self.slots[slot].value else {
            return Ok(None);
        };
        let mut bytes = vec![0; value.len()];
        self.read(slot, 0, &mut bytes)?;
        Ok(Some(bytes))
    }

    pub fn take(&mut self, slot: usize) -> Result<Option<Vec<u8>>> {
        let bytes = if matches!(&self.slots[slot].value, Some(Value::Memory(_))) {
            let Some(Value::Memory(bytes)) = self.slots[slot].value.take() else {
                unreachable!()
            };
            self.memory -= bytes.len();
            Some(bytes.into_vec())
        } else {
            self.get(slot)?
        };
        self.remove(slot);
        Ok(bytes)
    }

    pub fn remove(&mut self, slot: usize) {
        self.retire(slot);
        if self.slots.iter().all(|slot| slot.value.is_none()) {
            self.file = None;
            self.end = 0;
            for slot in &mut self.slots {
                slot.extent = None;
            }
        }
    }

    fn retire(&mut self, slot: usize) {
        if let Some(Value::Memory(bytes)) = self.slots[slot].value.take() {
            self.memory -= bytes.len();
        }
    }

    /// Compare only the sort spans, without loading complete spilled keys.
    pub fn compare(
        &mut self,
        a: usize,
        left: Range<usize>,
        b: usize,
        right: Range<usize>,
    ) -> Result<Ordering> {
        for (slot, range) in [(a, &left), (b, &right)] {
            let value = self.slots[slot]
                .value
                .as_ref()
                .ok_or_else(|| invalid("missing comparison slot"))?;
            if range.start > range.end || range.end > value.len() {
                return Err(invalid("invalid comparison span"));
            }
        }
        if let (Some(Value::Memory(a)), Some(Value::Memory(b))) =
            (&self.slots[a].value, &self.slots[b].value)
        {
            return Ok(a[left].cmp(&b[right]));
        }
        let mut a_bytes = [0; 8192];
        let mut b_bytes = [0; 8192];
        let common = left.len().min(right.len());
        let mut position = 0;
        while position < common {
            let length = (common - position).min(a_bytes.len());
            self.read(a, left.start + position, &mut a_bytes[..length])?;
            self.read(b, right.start + position, &mut b_bytes[..length])?;
            let order = a_bytes[..length].cmp(&b_bytes[..length]);
            if order != Ordering::Equal {
                return Ok(order);
            }
            position += length;
        }
        Ok(left.len().cmp(&right.len()))
    }

    fn read(&mut self, slot: usize, start: usize, bytes: &mut [u8]) -> Result<()> {
        let value = self.slots[slot]
            .value
            .as_ref()
            .ok_or_else(|| invalid("missing read slot"))?;
        let end = start
            .checked_add(bytes.len())
            .filter(|end| *end <= value.len())
            .ok_or_else(|| invalid("invalid read span"))?;
        match value {
            Value::Memory(value) => bytes.copy_from_slice(&value[start..end]),
            Value::Disk(_) => {
                let extent = self.slots[slot].extent.expect("disk slot extent");
                let offset = extent
                    .offset
                    .checked_add(u64::try_from(start).map_err(invalid)?)
                    .ok_or_else(|| invalid("read offset overflow"))?;
                let file = self.file.as_mut().expect("disk slot file");
                file.seek(SeekFrom::Start(offset)).map_err(invalid)?;
                file.read_exact(bytes).map_err(invalid)?;
            }
        }
        Ok(())
    }
}

fn invalid(error: impl std::fmt::Display) -> Error {
    Error::new(1, "InternalError", format!("merge byte storage: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spills_compare_exact_spans_and_reuse_growing_slots() {
        let mut slots = Slots::with_limit(6, 48);
        let mut expected = [
            vec![],
            vec![1; 32],
            vec![1; 6000],
            vec![1; 24000],
            vec![1; 9000],
            vec![1; 9000],
        ];
        expected[4][8192] = 2;
        expected[5][8999] = 0;
        for (i, value) in expected.iter().enumerate() {
            slots.set(i, value.clone()).unwrap();
            assert!(slots.memory <= slots.limit);
        }
        for a in 0..expected.len() {
            for b in 0..expected.len() {
                for start in [0, 17, 8191] {
                    let left = start.min(expected[a].len())..expected[a].len();
                    let right = start.min(expected[b].len())..expected[b].len();
                    assert_eq!(
                        slots.compare(a, left.clone(), b, right.clone()).unwrap(),
                        expected[a][left].cmp(&expected[b][right])
                    );
                }
            }
            assert_eq!(slots.get(a).unwrap().as_ref(), Some(&expected[a]));
        }
        assert!(slots.compare(0, 0..1, 1, 0..1).is_err());
        let mut peaks: Vec<_> = expected.iter().map(|bytes| bytes.len().max(4096)).collect();
        let mut high_water = 0;
        for iteration in 0..80 {
            let slot = 2 + iteration % 4;
            let length = [70000, 4000, 16000, 8000][iteration / 4 % 4];
            let value = vec![iteration as u8; length];
            peaks[slot] = peaks[slot].max(length);
            slots.set(slot, value.clone()).unwrap();
            assert_eq!(slots.get(slot).unwrap(), Some(value));
            assert!(slots.memory <= slots.limit);
            assert!(slots.end < 4 * peaks.iter().sum::<usize>() as u64);
            if iteration == 15 {
                high_water = slots.end;
            }
            if iteration > 15 {
                assert_eq!(slots.end, high_water);
            }
        }
        for i in 0..6 {
            slots.remove(i);
        }
        assert_eq!(slots.memory, 0);
        assert_eq!(slots.end, 0);
        assert!(slots.file.is_none());
        slots.set(0, vec![7; 32]).unwrap();
        assert_eq!(slots.take(0).unwrap(), Some(vec![7; 32]));
        assert_eq!(slots.take(0).unwrap(), None);
    }

    #[test]
    fn truncated_spills_report_errors_and_do_not_return_partial_keys() {
        let mut slots = Slots::with_limit(2, 0);
        slots.set(0, vec![3; 10000]).unwrap();
        slots.set(1, vec![3; 10000]).unwrap();
        slots.file.as_mut().unwrap().set_len(100).unwrap();
        assert!(slots.get(0).is_err());
        assert!(slots.take(1).is_err());
        assert!(slots.compare(0, 0..10000, 1, 0..10000).is_err());
        slots.remove(0);
        slots.remove(1);
        assert!(slots.file.is_none());
    }
}
