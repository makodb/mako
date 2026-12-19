//! Lexicographic seeks over a Cartesian product of component intervals.
use super::{invalid, successor, Plan};
use crate::{
    error::Result,
    index_bounds::{Bounds, Endpoint, Interval},
};
use std::cmp::Ordering;

pub(crate) enum Check {
    Valid,
    Seek(Vec<u8>),
    Done,
}

fn interval(field: &super::Component, position: usize, reverse: bool) -> &Interval {
    let down = field.descending != reverse;
    let intervals = &field.logical.intervals;
    &intervals[if down {
        intervals.len() - 1 - position
    } else {
        position
    }]
}

fn endpoint(interval: &Interval, down: bool, end: bool) -> &Endpoint {
    if down != end {
        &interval.upper
    } else {
        &interval.lower
    }
}

fn compare(value: &[u8], endpoint: &Endpoint, descending: bool, reverse: bool) -> Ordering {
    let order = value
        .iter()
        .map(|byte| if descending { !byte } else { *byte })
        .cmp(endpoint.key.iter().copied());
    if descending != reverse {
        order.reverse()
    } else {
        order
    }
}

fn append(output: &mut Vec<u8>, endpoint: &Endpoint, descending: bool) {
    output.extend(
        endpoint
            .key
            .iter()
            .map(|byte| if descending { !byte } else { *byte }),
    );
}

fn boundary(prefix: Vec<u8>, reverse: bool, exclusive: bool) -> Vec<u8> {
    if reverse != exclusive {
        successor(&prefix)
    } else {
        prefix
    }
}

impl Plan {
    pub fn step_single(&self) -> bool {
        let mut ranged = false;
        for field in &self.components {
            if field.logical.intervals.len() != 1 {
                return false;
            }
            if ranged && field.logical != Bounds::all() {
                return false;
            }
            let interval = &field.logical.intervals[0];
            ranged |= interval.lower != interval.upper;
        }
        true
    }

    /// Forward starts are inclusive lower positions; reverse starts are
    /// exclusive upper positions. Prefix successors include/exclude all ties.
    pub fn step_start(&self, reverse: bool) -> Option<Vec<u8>> {
        if self.components.is_empty()
            || self
                .components
                .iter()
                .any(|field| field.logical.intervals.is_empty())
        {
            return None;
        }
        Some(self.step_suffix(Vec::new(), 0, 0, reverse))
    }

    fn step_suffix(
        &self,
        mut prefix: Vec<u8>,
        first: usize,
        position: usize,
        reverse: bool,
    ) -> Vec<u8> {
        let mut exclusive = false;
        for (i, field) in self.components.iter().enumerate().skip(first) {
            let range = interval(field, if i == first { position } else { 0 }, reverse);
            let start = endpoint(range, field.descending != reverse, false);
            append(&mut prefix, start, field.descending);
            if !start.inclusive {
                exclusive = true;
                break;
            }
            // Type brackets can end at an encoded type prefix, before its
            // payload. Appending the next field would become part of that
            // payload (for example boolean false or numeric NaN) and skip keys.
            if crate::ordered_key::component_len(&start.key, false).ok() != Some(start.key.len()) {
                break;
            }
        }
        boundary(prefix, reverse, exclusive)
    }

    pub fn step_check(&self, key: &[u8], reverse: bool) -> Result<Check> {
        let end = key.len().checked_sub(12).ok_or_else(invalid)?;
        let mut offset = 0;
        let mut room = false;
        for (i, field) in self.components.iter().enumerate() {
            let rest = key.get(offset..end).ok_or_else(invalid)?;
            let length = crate::ordered_key::component_len(rest, field.descending)?;
            let value = &rest[..length];
            let count = field.logical.intervals.len();
            let (mut low, mut high) = (0, count);
            while low < high {
                let middle = low + (high - low) / 2;
                let bound = endpoint(
                    interval(field, middle, reverse),
                    field.descending != reverse,
                    true,
                );
                let order = compare(value, bound, field.descending, reverse);
                if order == Ordering::Greater || order == Ordering::Equal && !bound.inclusive {
                    low = middle + 1;
                } else {
                    high = middle;
                }
            }
            if low == count {
                return Ok(if room {
                    Check::Seek(boundary(key[..offset].to_vec(), reverse, true))
                } else {
                    Check::Done
                });
            }
            let range = interval(field, low, reverse);
            let start = endpoint(range, field.descending != reverse, false);
            let order = compare(value, start, field.descending, reverse);
            if order == Ordering::Less || order == Ordering::Equal && !start.inclusive {
                return Ok(Check::Seek(self.step_suffix(
                    key[..offset].to_vec(),
                    i,
                    low,
                    reverse,
                )));
            }
            let last = endpoint(range, field.descending != reverse, true);
            room |= low + 1 != count
                || !last.inclusive
                || compare(value, last, field.descending, reverse) == Ordering::Less;
            offset += length;
        }
        if offset != end
            && crate::ordered_key::component_len(&key[offset..end], false)? != end - offset
        {
            return Err(invalid());
        }
        Ok(Check::Valid)
    }
}
