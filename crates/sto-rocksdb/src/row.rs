//! One raw key in the table family per version. RocksDB appends the 16-byte
//! big-endian HLC. The value keeps the original HLC too, since compaction
//! below a history cutoff may zero the surviving timestamp suffix.
use crate::{history::stamp, CommitTime, Error, MakoTimestamp, Result};

pub(crate) const HEADER: usize = CommitTime::ENCODED_LEN + 8 + 1;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Version<V> {
    pub time: CommitTime,
    /// Zero is only the in-memory result of a missing key.
    pub generation: u64,
    /// A tagged deletion remains visible to point and range validation.
    pub value: Option<V>,
}

impl Version<Vec<u8>> {
    pub fn borrow(&self) -> Version<&[u8]> {
        Version {
            time: self.time,
            generation: self.generation,
            value: self.value.as_deref(),
        }
    }
}

pub(crate) struct Collapsed;
impl mako_rocksdb_store::versioned::CollapsedRow for Collapsed {
    fn is_delete(bytes: &[u8]) -> bool {
        bytes.len() == HEADER
            && Version::decode(bytes, MakoTimestamp::MAX)
                .is_ok_and(|v| v.value.is_none() && !v.time.is_zero())
    }
}

pub(crate) struct Write<'a> {
    pub table: u64,
    pub key: &'a [u8],
    pub timestamp: [u8; 16],
    pub bytes: Vec<u8>,
}

impl<'a> Version<&'a [u8]> {
    pub fn encode(self, table: u64, key: &[u8]) -> Result<Write<'_>> {
        let seed = self.time.is_zero() && self.generation == 1 && self.value.is_some();
        if self.generation == 0 || !(self.time.is_valid() || seed) {
            return Err(Error::InvalidCommand("invalid row generation or time"));
        }
        let mut bytes = Vec::with_capacity(HEADER + self.value.map_or(0, <[u8]>::len));
        bytes.extend_from_slice(&self.time.to_be_bytes());
        bytes.extend_from_slice(&self.generation.to_be_bytes());
        bytes.push(u8::from(self.value.is_some()));
        if let Some(value) = self.value {
            bytes.extend_from_slice(value);
        }
        Ok(Write {
            table,
            key,
            timestamp: self.time.timestamp().to_be_bytes(),
            bytes,
        })
    }

    #[inline]
    pub fn decode(bytes: &'a [u8], at: MakoTimestamp) -> Result<Self> {
        let (header, payload) = bytes
            .split_at_checked(HEADER)
            .ok_or_else(|| Error::Corruption("short row header".into()))?;
        let time = CommitTime::from_be_bytes(header[..20].try_into().unwrap())
            .ok_or_else(|| Error::Corruption("invalid row commit time".into()))?;
        if !crate::history_core::at_or_before(stamp(time.timestamp()), stamp(at)) {
            return Err(Error::Corruption("row newer than read timestamp".into()));
        }
        let generation = u64::from_be_bytes(header[20..28].try_into().unwrap());
        if generation == 0 || (time.is_zero() && (generation != 1 || header[28] != 1)) {
            return Err(Error::Corruption("invalid row generation".into()));
        }
        let value = match header[28] {
            1 => Some(payload),
            0 if payload.is_empty() => None,
            _ => return Err(Error::Corruption("invalid row tag or tombstone".into())),
        };
        Ok(Self {
            time,
            generation,
            value,
        })
    }

    #[inline]
    pub fn from_entry(bytes: &'a [u8], at: MakoTimestamp, suffix: &[u8]) -> Result<Self> {
        Self::from_entry_at(bytes, at, suffix, MakoTimestamp::ZERO)
    }

    #[inline]
    pub fn from_entry_at(
        bytes: &'a [u8],
        at: MakoTimestamp,
        suffix: &[u8],
        cut: MakoTimestamp,
    ) -> Result<Self> {
        let version = Self::decode(bytes, at)?;
        if !crate::history_core::valid_suffix(
            stamp(cut),
            stamp(version.time.timestamp()),
            suffix == &bytes[..16],
            suffix == [0; 16],
        ) {
            return Err(Error::Corruption("row timestamp mismatch".into()));
        }
        Ok(version)
    }

    /// Retire logically on application, so generation numbers on two replicas
    /// are identical even if only one has rewritten the physical marker.
    #[inline]
    pub fn retired(&self, cut: MakoTimestamp) -> bool {
        crate::history_core::retired_delete(
            stamp(cut),
            stamp(self.time.timestamp()),
            self.value.is_none(),
        )
    }

    #[inline]
    pub fn visible(self, cut: MakoTimestamp) -> Self {
        if self.retired(cut) {
            Self::default()
        } else {
            self
        }
    }

    pub fn owned(self) -> Version<Vec<u8>> {
        Version {
            time: self.time,
            generation: self.generation,
            value: self.value.map(Vec::from),
        }
    }
}

/// An unmanaged seed must already be in the sole row format. Inspect every
/// distinct timestamp RocksDB exposes, including versions behind the head.
pub(crate) fn visit_seed(
    snapshot: &mako_rocksdb_store::Snapshot,
    family: &str,
    mut visitor: impl FnMut(&[u8], &[u8]) -> Result<()>,
) -> Result<()> {
    snapshot.scan_versions(family, b"", None, |key, bytes, suffix| {
        let row = Version::from_entry(bytes, MakoTimestamp::ZERO, suffix)?;
        let value = row
            .value
            .ok_or(Error::InvalidCommand("deleted bootstrap row"))?;
        if key.len() > sto_core::limits::MAX_KEY || value.len() > sto_core::limits::MAX_VALUE {
            return Err(Error::TooLarge);
        }
        visitor(key, value)?;
        Ok(true)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sto_core::clock::distributed::DistributedTerm;

    #[test]
    fn one_entry_retains_full_time_generation_and_absent_or_empty_value() {
        let time = CommitTime::new(MakoTimestamp::MAX, DistributedTerm::new(u32::MAX).unwrap());
        for value in [None, Some(b"".as_slice()), Some(b"\0\xff")] {
            let version = Version {
                time,
                generation: u64::MAX,
                value,
            };
            let encoded = version.encode(7, b"raw\0\xff").unwrap();
            assert_eq!(encoded.table, 7);
            assert_eq!(encoded.key, b"raw\0\xff");
            assert_eq!(encoded.timestamp, [255; 16]);
            assert_eq!(&encoded.bytes[..28], &[255; 28]);
            assert_eq!(encoded.bytes[28], u8::from(value.is_some()));
            assert_eq!(&encoded.bytes[29..], value.unwrap_or_default());
            assert_eq!(
                Version::from_entry(&encoded.bytes, MakoTimestamp::MAX, &encoded.timestamp)
                    .unwrap(),
                version
            );
        }
    }

    #[test]
    fn malformed_or_misplaced_versions_never_decode_as_a_missing_key() {
        let time = CommitTime::new(MakoTimestamp::new(1, 2, 3).unwrap(), Default::default());
        let v = Version {
            time,
            generation: 1,
            value: None,
        };
        let write = v.encode(1, b"").unwrap();
        for n in 0..HEADER {
            assert!(matches!(
                Version::decode(&write.bytes[..n], MakoTimestamp::MAX),
                Err(Error::Corruption(_))
            ));
        }
        assert!(Version::from_entry(&write.bytes, MakoTimestamp::MAX, &[0; 16]).is_err());
        assert!(Version::decode(&write.bytes, MakoTimestamp::ZERO).is_err());
        let mut invalid = write.bytes.clone();
        invalid[12..16].fill(0);
        assert!(Version::decode(&invalid, MakoTimestamp::MAX).is_err());
        invalid = write.bytes.clone();
        invalid[20..28].fill(0);
        assert!(Version::decode(&invalid, MakoTimestamp::MAX).is_err());
        invalid = write.bytes.clone();
        invalid[28] = 2;
        assert!(Version::decode(&invalid, MakoTimestamp::MAX).is_err());
        invalid = write.bytes.clone();
        invalid.push(0);
        assert!(Version::decode(&invalid, MakoTimestamp::MAX).is_err());

        let seed = Version {
            time: CommitTime::ZERO,
            generation: 1,
            value: Some(b"".as_slice()),
        };
        let mut bytes = seed.encode(1, b"").unwrap().bytes;
        assert_eq!(
            Version::from_entry(&bytes, MakoTimestamp::ZERO, &[0; 16]).unwrap(),
            seed
        );
        for offset in [19, 27, 28] {
            let original = bytes[offset];
            bytes[offset] ^= 1;
            assert!(Version::decode(&bytes, MakoTimestamp::MAX).is_err());
            bytes[offset] = original;
        }
        for bad in [
            Version {
                generation: 0,
                ..seed
            },
            Version {
                generation: 2,
                ..seed
            },
            Version {
                value: None,
                ..seed
            },
            Version {
                time: CommitTime::new(MakoTimestamp::ZERO, DistributedTerm::new(1).unwrap()),
                ..seed
            },
        ] {
            assert!(bad.encode(1, b"").is_err());
        }
    }
}
