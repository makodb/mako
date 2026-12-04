//! Top/bottom selection retains an output separately from its compound sort key.
use super::super::super::sorting::Sorting;
use super::{
    super::error,
    selection::{compatibility_sort, pop_heap, push_heap},
};
use crate::{
    error::{Error, Result},
    expression::{compare_values, Context, Expression},
    expression_value::{Data, Value},
};
use bson::{Bson, Document};
use std::cmp::Ordering;

const MEMORY_LIMIT: usize = 100 * 1024 * 1024;

pub(super) fn parse(
    operand: &Bson,
    context: &Context,
    scalar: bool,
) -> Result<(Expression, Expression, Sorting)> {
    let fields = operand
        .as_document()
        .ok_or_else(|| error(5788001, "top/bottom specification must be an object"))?;
    let (mut initializer, mut output, mut sort) = (None, None, None);
    for (name, value) in fields {
        match name.as_str() {
            Some("n") if !scalar => initializer = Some(Expression::parse(value, context)?),
            Some("output") => output = Some(value),
            Some("sortBy") => {
                sort = Some(match value {
                    Bson::Document(document) => document.clone(),
                    Bson::Array(values) => values
                        .iter()
                        .enumerate()
                        .map(|(i, v)| (i.to_string(), v.clone()))
                        .collect::<Document>(),
                    _ => return Err(error(10065, "sortBy must be an object")),
                });
            }
            _ => return Err(error(5788002, "unknown top/bottom accumulator argument")),
        }
    }
    let initializer = if scalar {
        Expression::Constant(Value::from_bson(Bson::Int32(1))?)
    } else {
        initializer.ok_or_else(|| error(5788003, "top/bottom accumulator requires n"))?
    };
    let output = output.ok_or_else(|| error(5788004, "top/bottom accumulator requires output"))?;
    let sort = sort.ok_or_else(|| error(5788005, "top/bottom accumulator requires sortBy"))?;
    let sort = Sorting::accumulator_pattern(&sort)?;
    Ok((initializer, Expression::parse(output, context)?, sort))
}

#[derive(Clone)]
struct Entry {
    key: Vec<Value>,
    value: Value,
    sequence: u64,
}

impl Entry {
    fn memory(&self) -> usize {
        self.key.iter().fold(self.value.memory(), |bytes, value| {
            bytes.saturating_add(value.memory())
        })
    }
}

pub(in crate::aggregate::grouping) struct Ranked {
    heap: Vec<Entry>,
    directions: Vec<bool>,
    capacity: usize,
    bytes: usize,
    sequence: u64,
    bottom: bool,
    scalar: bool,
    classic: bool,
}

impl Ranked {
    pub fn new(capacity: usize, sort: &Sorting, bottom: bool, scalar: bool, classic: bool) -> Self {
        Self {
            heap: Vec::new(),
            directions: sort.directions().collect(),
            capacity,
            bytes: 0,
            sequence: 0,
            bottom,
            scalar,
            classic,
        }
    }

    pub fn memory(&self) -> usize {
        self.bytes
    }

    pub fn add(&mut self, key: Vec<Value>, value: Option<Value>) -> Result<()> {
        let entry = Entry {
            key,
            value: value.unwrap_or_else(Value::null),
            sequence: self.sequence,
        };
        let full = self.heap.len() == self.capacity;
        if full {
            let order = compare_keys(&entry.key, &self.heap[0].key, &self.directions)?;
            if order
                != if self.bottom {
                    Ordering::Greater
                } else {
                    Ordering::Less
                }
            {
                return Ok(());
            }
        }
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| error(15, "top/bottom sequence overflow"))?;
        self.bytes = self
            .bytes
            .saturating_sub(if full { self.heap[0].memory() } else { 0 })
            .saturating_add(entry.memory());
        if self.bytes > MEMORY_LIMIT {
            return Err(Error::new(
                146,
                "ExceededMemoryLimit",
                "top/bottom accumulator exceeded its memory limit",
            ));
        }
        let compare = comparator(&self.directions, self.classic, self.bottom);
        if full {
            pop_heap(&mut self.heap, &compare)?;
            *self.heap.last_mut().unwrap() = entry;
        } else {
            self.heap.push(entry);
        }
        let last = self.heap.len() - 1;
        push_heap(&mut self.heap, last, &compare)
    }

    pub fn value(mut self) -> Result<Value> {
        // Bottom selects the largest keys, but both operators return entries
        // in the original sort pattern's order, including classic tie order.
        compatibility_sort(
            &mut self.heap,
            &comparator(&self.directions, self.classic, false),
        )?;
        if self.scalar {
            Ok(self
                .heap
                .into_iter()
                .next()
                .map_or_else(Value::null, |entry| entry.value))
        } else {
            Ok(Value::array(
                self.heap.into_iter().map(|entry| entry.value).collect(),
            ))
        }
    }

    pub fn partial(&self) -> Value {
        let mut entries = self.heap.clone();
        if self.classic {
            entries.sort_unstable_by_key(|entry| entry.sequence);
        }
        Value::array(
            entries
                .into_iter()
                .map(|entry| Value::array(vec![Value::array(entry.key), entry.value]))
                .collect(),
        )
    }

    pub fn merge(&mut self, partial: &Value) -> Result<()> {
        let Data::Array(entries) = partial.data() else {
            unreachable!("private ranked accumulator state")
        };
        for entry in entries {
            let Data::Array(pair) = entry.data() else {
                unreachable!("private ranked entry")
            };
            let Data::Array(key) = pair[0].data() else {
                unreachable!("private ranked key")
            };
            self.add(key.clone(), Some(pair[1].clone()))?;
        }
        Ok(())
    }
}

fn compare_keys(left: &[Value], right: &[Value], directions: &[bool]) -> Result<Ordering> {
    for ((left, right), ascending) in left.iter().zip(right).zip(directions) {
        let order = compare_values(left, right)?;
        if order != Ordering::Equal {
            return Ok(if *ascending { order } else { order.reverse() });
        }
    }
    Ok(Ordering::Equal)
}

fn comparator(
    directions: &[bool],
    classic: bool,
    reverse: bool,
) -> impl Fn(&Entry, &Entry) -> Result<Ordering> + '_ {
    move |left, right| {
        let mut order = compare_keys(&left.key, &right.key, directions)?;
        if classic && order == Ordering::Equal {
            order = left.sequence.cmp(&right.sequence);
        }
        Ok(if reverse { order.reverse() } else { order })
    }
}
