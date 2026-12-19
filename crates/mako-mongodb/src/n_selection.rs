//! Bounded BSON minimum/maximum selection. Equal values retain their BSON tags.
use crate::n_accumulator::error;
use crate::selection_order::{compatibility_sort, pop_heap, push_heap};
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

#[derive(Clone)]
pub(crate) struct Selection {
    heap: Vec<Entry>,
    capacity: usize,
    sequence: u64,
    bytes: usize,
    maximum: bool,
    prefer_latest: bool,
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
            prefer_latest: false,
            classic,
        }
    }

    // A sliding frame selects from all live entries in sorted order. At a
    // tied maximum it reads backwards from the latest entry. A running
    // accumulator retains the earlier entries once its heap is full.
    pub fn use_window_ties(&mut self) {
        self.prefer_latest = self.maximum;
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
            let better = if self.maximum {
                Ordering::Greater
            } else {
                Ordering::Less
            };
            if order != better && !(order == Ordering::Equal && self.prefer_latest) {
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
