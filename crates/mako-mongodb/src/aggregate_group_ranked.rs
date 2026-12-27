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
    operator: &str,
    window: bool,
) -> Result<(Expression, Expression, Sorting)> {
    let scalar = matches!(operator, "$top" | "$bottom");
    let Some(fields) = operand.as_document() else {
        let mut failure = error(
            5788001,
            &format!("specification must be an object; found {operator}: "),
        );
        crate::bson_diagnostic::value(&mut failure.message, operand)?;
        return Err(failure);
    };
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
                    _ => {
                        return Err(error(
                            10065,
                            "invalid parameter: expected an object (sortBy)",
                        ))
                    }
                });
            }
            _ => {
                return Err(error(
                    5788002,
                    &format!("Unknown argument to {operator} '{name}'"),
                ))
            }
        }
    }
    let initializer = if scalar {
        Expression::Constant(Value::from_bson(Bson::Int32(1))?)
    } else {
        initializer.ok_or_else(|| error(5788003, "Missing value for 'n'"))?
    };
    let output = output.ok_or_else(|| error(5788004, "Missing value for 'output'"))?;
    let sort = sort.ok_or_else(|| error(5788005, "Missing value for 'sortBy'"))?;
    let sort = Sorting::accumulator_pattern(&sort)?;
    let output = Expression::parse(output, context)?;
    if window && matches!(fields.get("sortBy"), Some(Bson::Array(_))) {
        return Err(Error::new(
            5788604,
            "Location5788604",
            format!("expected 'sortBy' to already be an object in the arguments to {operator}"),
        ));
    }
    Ok((initializer, output, sort))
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

#[derive(Clone)]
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

/// A frame with a finite lower bound needs the candidates outside the
/// first/last N as well. Its stable key order includes the latest tied
/// values at the bottom, unlike a growing heap that ignores a boundary tie.
pub(in crate::aggregate::grouping) struct MovingRanked {
    entries: Vec<Entry>,
    directions: Vec<bool>,
    capacity: usize,
    bottom: bool,
    scalar: bool,
    bytes: usize,
}

impl MovingRanked {
    pub fn new(spec: &super::Spec, capacity: usize) -> Self {
        use super::Kind;
        Self {
            entries: Vec::new(),
            directions: spec.sort.as_ref().unwrap().directions().collect(),
            capacity,
            bottom: matches!(spec.kind, Kind::Bottom | Kind::BottomN),
            scalar: matches!(spec.kind, Kind::Top | Kind::Bottom),
            bytes: 0,
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    pub fn discard_prefix(&mut self, count: usize) {
        for entry in &mut self.entries {
            entry.sequence -= count as u64;
        }
    }

    pub fn advance(
        &mut self,
        spec: &super::Spec,
        inputs: &[Option<Value>],
        start: usize,
        end: usize,
        through: usize,
    ) -> Result<Value> {
        if start > 0 {
            self.entries.retain(|entry| {
                if entry.sequence < start as u64 {
                    self.bytes -= entry.memory();
                    return false;
                }
                true
            });
        }
        let begin = start.max(through);
        for (offset, row) in inputs[begin..end].iter().enumerate() {
            crate::session_cache::check_interrupt()?;
            let row = row.as_ref().expect("ranked window input is a row");
            let value = spec
                .expression
                .evaluate(row, None)?
                .unwrap_or_else(Value::null);
            let key = spec.sort.as_ref().unwrap().ranked_key(row, true)?;
            let entry = Entry {
                key,
                value,
                sequence: (begin + offset) as u64,
            };
            self.bytes = self.bytes.saturating_add(entry.memory());
            if self.bytes > MEMORY_LIMIT {
                return Err(Error::new(
                    146,
                    "ExceededMemoryLimit",
                    "top/bottom accumulator exceeded its memory limit",
                ));
            }
            let (mut lo, mut hi) = (0, self.entries.len());
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                if compare_keys(&self.entries[mid].key, &entry.key, &self.directions)?
                    == Ordering::Greater
                {
                    hi = mid;
                } else {
                    lo = mid + 1;
                }
            }
            self.entries.insert(lo, entry);
        }
        let n = self.capacity.min(self.entries.len());
        let first = if self.bottom {
            self.entries.len() - n
        } else {
            0
        };
        let selected = &self.entries[first..first + n];
        if self.scalar {
            return Ok(selected
                .first()
                .map_or_else(Value::null, |v| v.value.clone()));
        }
        Ok(Value::array(
            selected.iter().map(|e| e.value.clone()).collect(),
        ))
    }
}
