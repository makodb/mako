//! Bounded BSON minimum/maximum selection. Equal values retain their BSON tags.
use super::super::error;
use crate::{
    error::{Error, Result},
    expression::compare_values,
    expression_value::Value,
};
use std::cmp::Ordering;

const MEMORY_LIMIT: usize = 100 * 1024 * 1024;

#[derive(Clone)]
struct Entry {
    value: Value,
    sequence: u64,
}

pub(in crate::aggregate::grouping) struct Selection {
    heap: Vec<Entry>,
    capacity: usize,
    sequence: u64,
    bytes: usize,
    maximum: bool,
    classic: bool,
}

impl Selection {
    pub fn new(capacity: usize, maximum: bool, classic: bool) -> Self {
        Self {
            heap: Vec::new(),
            capacity,
            sequence: 0,
            bytes: 0,
            maximum,
            classic,
        }
    }

    pub fn memory(&self) -> usize {
        self.bytes
    }

    pub fn add(&mut self, value: Option<Value>) -> Result<()> {
        let Some(value) = value.filter(|value| !value.is_nullish()) else {
            return Ok(());
        };
        let compare = comparator(self.maximum, self.classic);
        let full = self.heap.len() == self.capacity;
        if full {
            let order = compare_values(&value, &self.heap[0].value)?;
            if order
                != if self.maximum {
                    Ordering::Greater
                } else {
                    Ordering::Less
                }
            {
                return Ok(());
            }
        }
        let removed = if full { self.heap[0].value.memory() } else { 0 };
        self.bytes = self
            .bytes
            .saturating_sub(removed)
            .saturating_add(value.memory());
        if self.bytes > MEMORY_LIMIT {
            return Err(Error::new(
                146,
                "ExceededMemoryLimit",
                "N accumulator exceeded its memory limit",
            ));
        }
        let entry = Entry {
            value,
            sequence: self.sequence,
        };
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| error(15, "N accumulator sequence overflow"))?;
        if full {
            // Removing the old root before inserting its replacement preserves
            // the newer executor's observable equal-value heap layout.
            pop_heap(&mut self.heap, &compare)?;
            *self.heap.last_mut().unwrap() = entry;
        } else {
            self.heap.push(entry);
        }
        let last = self.heap.len() - 1;
        push_heap(&mut self.heap, last, &compare)
    }

    pub fn partial(&self) -> Value {
        let mut entries = self.heap.clone();
        if self.classic {
            // Reassign sequence numbers in input order when merging runs.
            entries.sort_unstable_by_key(|entry| entry.sequence);
        }
        Value::array(entries.into_iter().map(|entry| entry.value).collect())
    }

    pub fn value(mut self) -> Result<Value> {
        compatibility_sort(&mut self.heap, &comparator(self.maximum, self.classic))?;
        Ok(Value::array(
            self.heap.into_iter().map(|entry| entry.value).collect(),
        ))
    }
}

fn comparator(maximum: bool, classic: bool) -> impl Fn(&Entry, &Entry) -> Result<Ordering> {
    move |left, right| {
        let mut order = compare_values(&left.value, &right.value)?;
        if classic && order == Ordering::Equal {
            order = left.sequence.cmp(&right.sequence);
        }
        Ok(if maximum { order.reverse() } else { order })
    }
}

type Compare<'a, T> = &'a dyn Fn(&T, &T) -> Result<Ordering>;

pub(super) fn push_heap<T>(
    values: &mut [T],
    mut position: usize,
    compare: Compare<'_, T>,
) -> Result<()> {
    while position > 0 {
        let parent = (position - 1) / 2;
        if compare(&values[parent], &values[position])? != Ordering::Less {
            break;
        }
        values.swap(parent, position);
        position = parent;
    }
    Ok(())
}

pub(super) fn pop_heap<T>(values: &mut [T], compare: Compare<'_, T>) -> Result<()> {
    if values.len() < 2 {
        return Ok(());
    }
    let remaining = values.len() - 1;
    values.swap(0, remaining);
    adjust_heap(&mut values[..remaining], 0, compare)
}

fn adjust_heap<T>(values: &mut [T], mut position: usize, compare: Compare<'_, T>) -> Result<()> {
    // Descend to a leaf, choosing the right child on equal values, then raise
    // the displaced entry. An early-stop sift changes equal BSON payloads.
    let top = position;
    while position < values.len() / 2 {
        let left = position * 2 + 1;
        let right = left + 1;
        let child = if right < values.len()
            && compare(&values[left], &values[right])? != Ordering::Greater
        {
            right
        } else {
            left
        };
        values.swap(position, child);
        position = child;
    }
    while position > top {
        let parent = (position - 1) / 2;
        if compare(&values[parent], &values[position])? != Ordering::Less {
            break;
        }
        values.swap(parent, position);
        position = parent;
    }
    Ok(())
}

// The pinned Linux reference uses median-of-three introsort with a 16-entry
// insertion threshold. Its tie permutations are observable for numerically
// equal BSON values. This independent, fallible implementation keeps that
// ordering without depending on Rust's evolving unstable-sort algorithm.
pub(super) fn compatibility_sort<T>(values: &mut [T], compare: Compare<'_, T>) -> Result<()> {
    if values.len() < 2 {
        return Ok(());
    }
    let depth = 2 * values.len().ilog2();
    partition_sort(values, depth, compare)?;
    for index in 1..values.len() {
        let mut position = index;
        while position > 0 && compare(&values[position], &values[position - 1])? == Ordering::Less {
            values.swap(position, position - 1);
            position -= 1;
        }
    }
    Ok(())
}

fn partition_sort<T>(mut values: &mut [T], mut depth: u32, compare: Compare<'_, T>) -> Result<()> {
    while values.len() > 16 {
        if depth == 0 {
            for root in (0..values.len() / 2).rev() {
                adjust_heap(values, root, compare)?;
            }
            for end in (2..=values.len()).rev() {
                pop_heap(&mut values[..end], compare)?;
            }
            return Ok(());
        }
        depth -= 1;
        let (a, b, c) = (1, values.len() / 2, values.len() - 1);
        let median = if compare(&values[a], &values[b])? == Ordering::Less {
            if compare(&values[b], &values[c])? == Ordering::Less {
                b
            } else if compare(&values[a], &values[c])? == Ordering::Less {
                c
            } else {
                a
            }
        } else if compare(&values[a], &values[c])? == Ordering::Less {
            a
        } else if compare(&values[b], &values[c])? == Ordering::Less {
            c
        } else {
            b
        };
        values.swap(0, median);
        let (mut left, mut right) = (1, values.len());
        loop {
            while compare(&values[left], &values[0])? == Ordering::Less {
                left += 1;
            }
            right -= 1;
            while compare(&values[0], &values[right])? == Ordering::Less {
                right -= 1;
            }
            if left >= right {
                break;
            }
            values.swap(left, right);
            left += 1;
        }
        let (lower, upper) = values.split_at_mut(left);
        partition_sort(upper, depth, compare)?;
        values = lower;
    }
    Ok(())
}
