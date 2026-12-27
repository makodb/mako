//! Value-level bit and clock updates. Paths and document validation live in update.
use crate::error::{Error, Result};
use bson::{Bson, DateTime, Document, Timestamp};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

enum BitOperation {
    And,
    Or,
    Xor,
}

pub(crate) struct Bitwise {
    operations: Vec<(BitOperation, i64)>,
    wide: bool,
}

impl Bitwise {
    pub fn parse(value: &Bson) -> Result<Self> {
        let document = value
            .as_document()
            .filter(|document| !document.is_empty())
            .ok_or_else(|| Error::bad_value("bit update needs a nonempty object"))?;
        let mut operations = Vec::new();
        let mut wide = false;
        for (name, value) in document {
            let operation = match name.as_str() {
                Some("and") => BitOperation::And,
                Some("or") => BitOperation::Or,
                Some("xor") => BitOperation::Xor,
                _ => return Err(Error::bad_value("unknown bit update operation")),
            };
            let value = match value {
                Bson::Int32(value) => i64::from(*value),
                Bson::Int64(value) => {
                    wide = true;
                    *value
                }
                _ => return Err(Error::bad_value("bit update requires an integer operand")),
            };
            operations.push((operation, value));
        }
        Ok(Self { operations, wide })
    }

    pub fn apply(&self, previous: Option<&Bson>) -> Result<Bson> {
        let (mut value, wide) = match previous {
            None => (0, self.wide),
            Some(Bson::Int32(value)) => (i64::from(*value), self.wide),
            Some(Bson::Int64(value)) => (*value, true),
            _ => return Err(Error::bad_value("bit update requires an integer field")),
        };
        for (operation, operand) in &self.operations {
            value = match operation {
                BitOperation::And => value & operand,
                BitOperation::Or => value | operand,
                BitOperation::Xor => value ^ operand,
            };
        }
        Ok(if wide {
            Bson::Int64(value)
        } else {
            Bson::Int32(value as i32)
        })
    }
}

pub(crate) enum CurrentDate {
    Date,
    Timestamp,
}

impl CurrentDate {
    pub fn parse(value: &Bson) -> Result<Self> {
        match value {
            Bson::Boolean(_) => Ok(Self::Date),
            Bson::Document(document) if document.len() == 1 => {
                match document.get_str("$type").ok() {
                    Some("date") => Ok(Self::Date),
                    Some("timestamp") => Ok(Self::Timestamp),
                    _ => Err(Error::bad_value("unknown current-date type")),
                }
            }
            _ => Err(Error::bad_value("invalid current-date operand")),
        }
    }

    pub fn value(&self, clock: &Clock) -> Result<Bson> {
        Ok(match self {
            Self::Date => Bson::DateTime(clock.date()),
            Self::Timestamp => Bson::Timestamp(clock.timestamp()?),
        })
    }
}

/// One local clock per server store, shared by all connections. Ticks are
/// consumed when a field executes, including when the document later rolls back.
/// Replica members also observe logical times before reserving an oplog slot.
#[derive(Default)]
pub(crate) struct Clock {
    last: AtomicU64,
    #[cfg(test)]
    fixed_date: Option<DateTime>,
}

impl Clock {
    pub fn replace_empty_timestamps(&self, document: &mut Document) -> Result<()> {
        for (name, value) in document.iter_mut() {
            if name != "_id"
                && matches!(
                    value,
                    Bson::Timestamp(Timestamp {
                        time: 0,
                        increment: 0
                    })
                )
            {
                *value = Bson::Timestamp(self.timestamp()?);
            }
        }
        Ok(())
    }

    pub fn current(&self) -> Option<Timestamp> {
        let value = self.last.load(Ordering::Acquire);
        (value != 0).then_some(Timestamp {
            time: (value >> 32) as u32,
            increment: value as u32,
        })
    }

    #[cfg(test)]
    pub fn with_date(date: DateTime) -> Self {
        Self {
            last: AtomicU64::new(0),
            fixed_date: Some(date),
        }
    }

    fn date(&self) -> DateTime {
        #[cfg(test)]
        if let Some(date) = self.fixed_date {
            return date;
        }
        DateTime::now()
    }

    pub(crate) fn observe(&self, timestamp: Timestamp) {
        let stamp = (u64::from(timestamp.time) << 32) | u64::from(timestamp.increment);
        self.last.fetch_max(stamp, Ordering::AcqRel);
    }

    pub(crate) fn timestamp(&self) -> Result<Timestamp> {
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|duration| u32::try_from(duration.as_secs()).ok())
            .ok_or_else(|| Error::new(1, "InternalError", "timestamp clock is out of range"))?;
        self.tick_at(seconds)
    }

    fn tick_at(&self, seconds: u32) -> Result<Timestamp> {
        let wall = (u64::from(seconds) << 32) + 1;
        let advance = |previous: u64| {
            // The wire protocol bounds each component to a signed 32-bit
            // maximum. A client may gossip the last tick in this second.
            if previous as u32 == i32::MAX as u32 {
                (previous & !u64::from(u32::MAX)).checked_add((1u64 << 32) + 1)
            } else {
                previous.checked_add(1)
            }
            .map(|next| next.max(wall))
        };
        let previous = self
            .last
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, advance)
            .map_err(|_| Error::new(1, "InternalError", "timestamp clock is exhausted"))?;
        let next = advance(previous).expect("the previous value was advanced");
        Ok(Timestamp {
            time: (next >> 32) as u32,
            increment: next as u32,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_clock_ticks_are_unique_and_contiguous() {
        let clock = std::sync::Arc::new(Clock::default());
        let threads = (0..8)
            .map(|_| {
                let clock = std::sync::Arc::clone(&clock);
                std::thread::spawn(move || {
                    (0..100)
                        .map(|_| clock.tick_at(10).unwrap())
                        .collect::<Vec<_>>()
                })
            })
            .collect::<Vec<_>>();
        let mut ticks = threads
            .into_iter()
            .flat_map(|thread| thread.join().unwrap())
            .collect::<Vec<_>>();
        ticks.sort();
        assert_eq!(
            ticks,
            (1..=800)
                .map(|increment| Timestamp {
                    time: 10,
                    increment
                })
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn timestamp_clock_handles_backward_time_rollover_and_exhaustion() {
        let clock = Clock::default();
        assert_eq!(
            clock.tick_at(10).unwrap(),
            Timestamp {
                time: 10,
                increment: 1
            }
        );
        assert_eq!(
            clock.tick_at(9).unwrap(),
            Timestamp {
                time: 10,
                increment: 2
            }
        );
        assert_eq!(
            clock.tick_at(12).unwrap(),
            Timestamp {
                time: 12,
                increment: 1
            }
        );
        clock.observe(Timestamp {
            time: 12,
            increment: i32::MAX as u32,
        });
        assert_eq!(
            clock.tick_at(12).unwrap(),
            Timestamp {
                time: 13,
                increment: 1
            }
        );
        clock
            .last
            .store((12u64 << 32) | u64::from(u32::MAX), Ordering::Relaxed);
        assert_eq!(
            clock.tick_at(12).unwrap(),
            Timestamp {
                time: 13,
                increment: 0
            }
        );
        clock.last.store(u64::MAX, Ordering::Relaxed);
        assert!(clock.tick_at(u32::MAX).is_err());
        assert_eq!(clock.last.load(Ordering::Relaxed), u64::MAX);
    }
}
