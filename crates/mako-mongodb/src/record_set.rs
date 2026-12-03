//! Exact cursor deduplication with bounded memory and anonymous spill files.
//! Sorted runs merge by level, so lookups visit logarithmically many files.
use crate::error::{Error, Result};
use std::collections::HashSet;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};

const MEMORY_BYTES: usize = 8 * 1024 * 1024;
const ENTRY_OVERHEAD: usize = 64;
const MAX_IDENTITY_BYTES: usize = sto_rocksdb::MAX_KEY_BYTES + 13;

pub(crate) struct RecordSet {
    memory: HashSet<Box<[u8]>>,
    bytes: usize,
    limit: usize,
    levels: Vec<Option<Run>>,
}

impl RecordSet {
    pub fn new() -> Self {
        Self {
            memory: HashSet::new(),
            bytes: 0,
            limit: MEMORY_BYTES,
            levels: Vec::new(),
        }
    }

    pub fn insert(&mut self, key: Vec<u8>) -> Result<bool> {
        if key.len() > MAX_IDENTITY_BYTES {
            return Err(Error::new(
                1,
                "InternalError",
                "record identity exceeds spill format",
            ));
        }
        if self.contains(&key)? {
            return Ok(false);
        }
        self.bytes = self.bytes.saturating_add(key.len() + ENTRY_OVERHEAD);
        self.memory.insert(key.into_boxed_slice());
        if self.bytes >= self.limit {
            self.spill()?;
        }
        Ok(true)
    }

    pub fn contains(&mut self, key: &[u8]) -> Result<bool> {
        if self.memory.contains(key) {
            return Ok(true);
        }
        for run in self.levels.iter_mut().flatten() {
            if run.contains(key)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn spill(&mut self) -> Result<()> {
        let mut keys = std::mem::take(&mut self.memory)
            .into_iter()
            .collect::<Vec<_>>();
        self.bytes = 0;
        keys.sort_unstable();
        let mut writer = RunWriter::new()?;
        for key in keys {
            writer.push(&key)?;
        }
        let mut run = writer.finish()?;
        let mut level = 0;
        loop {
            if level == self.levels.len() {
                self.levels.push(Some(run));
                break;
            }
            let Some(previous) = self.levels[level].take() else {
                self.levels[level] = Some(run);
                break;
            };
            run = previous.merge(run)?;
            level += 1;
        }
        Ok(())
    }
}

struct Run {
    file: File,
    count: u64,
    index: u64,
}

impl Run {
    fn contains(&mut self, key: &[u8]) -> Result<bool> {
        let (mut low, mut high) = (0, self.count);
        while low < high {
            let middle = low + (high - low) / 2;
            self.file
                .seek(SeekFrom::Start(self.index + middle * 8))
                .map_err(io_error)?;
            let mut offset = [0; 8];
            self.file.read_exact(&mut offset).map_err(io_error)?;
            self.file
                .seek(SeekFrom::Start(u64::from_le_bytes(offset)))
                .map_err(io_error)?;
            let candidate = read_key(&mut self.file)?;
            match candidate.as_slice().cmp(key) {
                std::cmp::Ordering::Less => low = middle + 1,
                std::cmp::Ordering::Greater => high = middle,
                std::cmp::Ordering::Equal => return Ok(true),
            }
        }
        Ok(false)
    }

    fn reader(mut self) -> Result<RunReader> {
        self.file.rewind().map_err(io_error)?;
        Ok(RunReader {
            file: BufReader::new(self.file),
            remaining: self.count,
        })
    }

    fn merge(self, other: Self) -> Result<Self> {
        let (mut left, mut right) = (self.reader()?, other.reader()?);
        let (mut a, mut b) = (left.next()?, right.next()?);
        let mut writer = RunWriter::new()?;
        while a.is_some() || b.is_some() {
            let take_left = match (&a, &b) {
                (Some(a), Some(b)) => a <= b,
                (Some(_), None) => true,
                _ => false,
            };
            if take_left {
                writer.push(a.as_ref().unwrap())?;
                a = left.next()?;
            } else {
                writer.push(b.as_ref().unwrap())?;
                b = right.next()?;
            }
        }
        writer.finish()
    }
}

struct RunReader {
    file: BufReader<File>,
    remaining: u64,
}

impl RunReader {
    fn next(&mut self) -> Result<Option<Vec<u8>>> {
        if self.remaining == 0 {
            return Ok(None);
        }
        self.remaining -= 1;
        read_key(&mut self.file).map(Some)
    }
}

struct RunWriter {
    data: BufWriter<File>,
    offsets: BufWriter<File>,
    bytes: u64,
    count: u64,
}

impl RunWriter {
    fn new() -> Result<Self> {
        Ok(Self {
            data: BufWriter::new(tempfile::tempfile().map_err(io_error)?),
            offsets: BufWriter::new(tempfile::tempfile().map_err(io_error)?),
            bytes: 0,
            count: 0,
        })
    }

    fn push(&mut self, key: &[u8]) -> Result<()> {
        let length = u32::try_from(key.len())
            .map_err(|_| Error::new(1, "InternalError", "record identity exceeds spill format"))?;
        self.offsets
            .write_all(&self.bytes.to_le_bytes())
            .map_err(io_error)?;
        self.data
            .write_all(&length.to_le_bytes())
            .map_err(io_error)?;
        self.data.write_all(key).map_err(io_error)?;
        self.bytes += 4 + u64::from(length);
        self.count += 1;
        Ok(())
    }

    fn finish(self) -> Result<Run> {
        let mut data = self
            .data
            .into_inner()
            .map_err(|error| io_error(error.into_error()))?;
        let mut offsets = self
            .offsets
            .into_inner()
            .map_err(|error| io_error(error.into_error()))?;
        offsets.rewind().map_err(io_error)?;
        std::io::copy(&mut offsets, &mut data).map_err(io_error)?;
        Ok(Run {
            file: data,
            count: self.count,
            index: self.bytes,
        })
    }
}

fn read_key(reader: &mut impl Read) -> Result<Vec<u8>> {
    let mut length = [0; 4];
    reader.read_exact(&mut length).map_err(io_error)?;
    let length = u32::from_le_bytes(length) as usize;
    // Record references consist of a bounded storage key and a small token.
    if length > MAX_IDENTITY_BYTES {
        return Err(Error::new(
            1,
            "InternalError",
            "invalid spilled record identity",
        ));
    }
    let mut key = vec![0; length];
    reader.read_exact(&mut key).map_err(io_error)?;
    Ok(key)
}

fn io_error(error: std::io::Error) -> Error {
    Error::new(
        1,
        "InternalError",
        format!("cursor record set I/O: {error}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spilled_history_matches_an_independent_set_across_compactions() {
        let mut actual = RecordSet::new();
        actual.limit = 512;
        let mut expected = std::collections::BTreeSet::new();
        let mut state = 17u64;
        for index in 0..4000 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            let number = (state >> 32) % 1000;
            let mut key = vec![0; number as usize % 39];
            key.extend(number.to_be_bytes());
            assert_eq!(actual.contains(&key).unwrap(), expected.contains(&key));
            assert_eq!(actual.insert(key.clone()).unwrap(), expected.insert(key));
            assert!(actual.bytes < actual.limit);
            assert!(actual.levels.len() <= 10);
            if index % 137 == 0 {
                for key in &expected {
                    assert!(!actual.insert(key.clone()).unwrap());
                }
            }
        }
        for key in expected {
            assert!(!actual.insert(key).unwrap());
        }
    }

    #[test]
    fn empty_prefix_and_large_identities_remain_exact_after_spill() {
        let mut set = RecordSet::new();
        set.limit = 128;
        let mut keys = vec![vec![], vec![0], vec![0, 0], vec![255], vec![255, 0]];
        for suffix in [0, 1, 254, 255] {
            let mut key = vec![42; 1024 * 1024];
            key.push(suffix);
            keys.push(key);
        }
        for key in &keys {
            assert!(set.insert(key.clone()).unwrap());
            assert!(set.bytes < set.limit);
        }
        for key in keys.into_iter().rev() {
            assert!(!set.insert(key).unwrap());
        }
        assert!(set.insert(vec![0, 0, 0]).unwrap());
    }
}
