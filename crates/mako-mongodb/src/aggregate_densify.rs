//! Generate missing values on a sorted stream. Each partition keeps its last
//! point. The stage holds at most one source row while filling the gap before it.
use super::{grouping, lookup, Stage};
use crate::{
    arithmetic::{Arithmetic, Binary, Total},
    compare::{compare, rank},
    error::{Error, Result},
    expression::{add_millis, compare_values, Dependencies, Expression},
    expression_value::Value,
    session_cache::check_interrupt,
};
use bson::{doc, Bson, DateTime, Document, FieldName};
use mako_mongodb_calendar::{TimeZone, Unit};
use std::{cmp::Ordering, collections::HashMap};

#[path = "aggregate_densify_spec.rs"]
mod spec;

const MAX_GENERATED: usize = 500_000;
const MEMORY_LIMIT: usize = 100 * 1024 * 1024;

enum Step {
    Number(Bson),
    Date(Unit, i64),
}

enum Bounds {
    Full,
    Partition,
    Explicit(Box<[Bson; 2]>),
}

impl Step {
    fn advance(&self, point: &Bson) -> Result<Bson> {
        match self {
            Self::Number(increment) => {
                let mut sum = Total::new(Arithmetic::Add);
                sum.add(point)?;
                sum.add(increment)?;
                Ok(sum.value())
            }
            Self::Date(unit, amount) => {
                let date = point.as_datetime().expect("validated date point");
                let millis = add_millis(date.timestamp_millis(), *unit, *amount, &TimeZone::utc())?;
                Ok(Bson::DateTime(DateTime::from_millis(millis)))
            }
        }
    }

    fn before(&self, point: &Bson) -> Result<Bson> {
        match self {
            Self::Number(increment) => Binary::Subtract.apply(point, increment, true),
            Self::Date(unit, amount) => Self::Date(*unit, -amount).advance(point),
        }
    }

    fn read(&self, row: &Value, path: &[FieldName]) -> Result<Option<Bson>> {
        // The densified path does not traverse arrays. Partition expressions do.
        let Some(value) = path.iter().try_fold(row, |parent, part| parent.get(part)) else {
            return Ok(None);
        };
        if value.is_nullish() {
            return Ok(None);
        }
        match (self, value.scalar()) {
            (Self::Number(_), Some(number)) if rank(number) == 10 => Ok(Some(number.clone())),
            (Self::Date(..), Some(date @ Bson::DateTime(_))) => Ok(Some(date.clone())),
            (_, Some(Bson::DateTime(_))) => Err(Error::new(
                6053600,
                "Location6053600",
                "Encountered date densify value in collection when step does not have a date unit.",
            )),
            (_, Some(number)) if rank(number) == 10 => Err(Error::new(
                6053600,
                "Location6053600",
                "Encountered numeric densify value in collection when step has a date unit.",
            )),
            _ => Err(Error::new(
                5733201,
                "Location5733201",
                "Densify field type must be numeric or a date",
            )),
        }
    }
}

struct Partition {
    key: Value,
    previous: Bson,
}

struct Pending {
    partition: usize,
    point: Bson,
    row: Value,
}

pub(super) struct Densify {
    specification: Document,
    path: Vec<FieldName>,
    partition: Option<Expression>,
    bounds: Bounds,
    step: Step,
    low: Option<Bson>,
    high: Option<Bson>,
    buckets: HashMap<u64, Vec<usize>>,
    groups: Vec<Partition>,
    pending: Option<Pending>,
    seeded: bool,
    draining: bool,
    bytes: usize,
    generated: usize,
}

pub(super) fn parse(operand: &Bson, allow_disk: bool) -> Result<[Stage; 2]> {
    spec::parse(operand, allow_disk)
}

impl Densify {
    fn new(
        specification: Document,
        path: Vec<FieldName>,
        partition: Option<Expression>,
        bounds: Bounds,
        step: Step,
    ) -> Self {
        Self {
            specification,
            path,
            partition,
            bounds,
            step,
            low: None,
            high: None,
            buckets: HashMap::new(),
            groups: Vec::new(),
            pending: None,
            seeded: false,
            draining: false,
            bytes: 0,
            generated: 0,
        }
    }

    pub fn describe(&self) -> Document {
        doc! {"$_internalDensify":self.specification.clone()}
    }

    pub fn preserves_order(&self) -> bool {
        self.partition.is_none() || !matches!(self.bounds, Bounds::Full)
    }

    pub fn dependencies(&mut self, deps: &mut Dependencies) {
        deps.insert(&self.path);
        if let Some(partition) = &mut self.partition {
            partition.dependencies(deps);
        }
    }

    fn register(&mut self, key: Value, start: Bson) -> Result<usize> {
        self.bytes = self
            .bytes
            .saturating_add(key.memory())
            .saturating_add(std::mem::size_of::<Partition>());
        if self.bytes > MEMORY_LIMIT {
            return Err(Error::new(
                6007200,
                "Location6007200",
                format!("$densify exceeded memory limit of {MEMORY_LIMIT}"),
            ));
        }
        let index = self.groups.len();
        self.groups.push(Partition {
            key,
            previous: start,
        });
        Ok(index)
    }

    // An explicit range without partition fields can produce rows even with
    // no input. The first arithmetic operation precedes the first source row.
    fn initialize(&mut self) -> Result<()> {
        if self.groups.is_empty() && self.partition.is_none() {
            if let Bounds::Explicit(pair) = &self.bounds {
                self.register(Value::object(Vec::new()), self.step.before(&pair[0])?)?;
                self.seeded = true;
            }
        }
        Ok(())
    }

    fn group(&mut self, row: &Value, point: &Bson) -> Result<(usize, bool)> {
        let Some(partition) = &self.partition else {
            if self.groups.is_empty() {
                self.register(Value::object(Vec::new()), point.clone())?;
                return Ok((0, true));
            }
            // Subtracting a step can round back to the lower bound. The
            // first real row still replaces that synthetic starting value.
            return Ok((0, std::mem::take(&mut self.seeded)));
        };
        let key = partition
            .evaluate(row, None)?
            .expect("partition projection is an object");
        let hash = grouping::digest(&key)?;
        if let Some(entries) = self.buckets.get(&hash) {
            for &index in entries {
                if compare_values(&self.groups[index].key, &key)? == Ordering::Equal {
                    return Ok((index, false));
                }
            }
        }
        let index = self.register(key, point.clone())?;
        self.buckets.entry(hash).or_default().push(index);
        Ok((index, true))
    }

    pub fn push(&mut self, row: Value) -> Result<Option<Value>> {
        self.initialize()?;
        let Some(point) = self.step.read(&row, &self.path)? else {
            return Ok(Some(row));
        };
        let (partition, first) = self.group(&row, &point)?;
        let previous = &mut self.groups[partition].previous;
        match &self.bounds {
            Bounds::Full => {
                self.high = Some(point.clone());
                let start = self.low.get_or_insert_with(|| point.clone());
                if first {
                    if compare(start, &point)? == Ordering::Equal {
                        return Ok(Some(row));
                    }
                    // Emit the prefix while the real row is still pending.
                    // A real point exactly one step after the minimum must
                    // advance the grid before we release it.
                    *previous = self.step.before(start)?;
                }
            }
            Bounds::Partition if first => return Ok(Some(row)),
            Bounds::Partition => (),
            Bounds::Explicit(pair) => {
                let lo = &pair[0];
                match compare(&point, lo)? {
                    Ordering::Less => return Ok(Some(row)),
                    Ordering::Equal => {
                        if first || compare(previous, lo)? != Ordering::Equal {
                            *previous = point;
                        }
                        return Ok(Some(row));
                    }
                    Ordering::Greater => (),
                }
                // An intervening real row starts a fresh gap. Subtraction
                // followed by addition is observable for month ends, floating
                // point, decimal exponents and integer overflow.
                if first || compare(previous, lo)? == Ordering::Less {
                    *previous = self.step.before(lo)?;
                }
            }
        }
        self.pending = Some(Pending {
            partition,
            point,
            row,
        });
        self.next()
    }

    pub fn finish(&mut self) -> Result<()> {
        self.initialize()?;
        self.buckets = HashMap::new();
        self.draining = true;
        Ok(())
    }

    pub fn clear(&mut self) {
        self.pending = None;
        self.groups = Vec::new();
        self.buckets = HashMap::new();
        self.draining = false;
        self.generated = 0;
    }

    fn generate(&mut self, index: usize, point: Bson) -> Result<Option<Value>> {
        let group = &mut self.groups[index];
        if self
            .path
            .iter()
            .try_fold(&group.key, |value, name| value.get(name))
            .is_some()
        {
            return Err(Error::new(
                5733306,
                "Location5733306",
                "DocGenerator cannot include field that is being densified",
            ));
        }
        group.previous = point.clone();
        let value = Value::from_bson(point)?;
        self.generated += 1;
        let row = if self.partition.is_none() && self.path.len() == 1 {
            Value::object(vec![(self.path[0].clone(), value)])
        } else {
            lookup::write(&group.key, &self.path, value)
        };
        Ok(Some(row))
    }

    pub fn next(&mut self) -> Result<Option<Value>> {
        check_interrupt()?;
        // The counter is checked on the next request. A following $limit
        // can consume point 500001 and then close the stage without an error.
        if self.generated > MAX_GENERATED {
            return Err(Error::new(
                5897900,
                "Location5897900",
                format!(
                    "Generated {} documents in $densify, which is over the limit of {MAX_GENERATED}. Increase the 'internalQueryMaxAllowedDensifyDocs' parameter to allow more generated documents",
                    self.generated
                ),
            ));
        }
        if let Some(pending) = &self.pending {
            let group = &mut self.groups[pending.partition];
            let next = self.step.advance(&group.previous)?;
            let within = match &self.bounds {
                Bounds::Explicit(pair) => compare(&next, &pair[1])? == Ordering::Less,
                _ => true,
            };
            if within {
                match compare(&next, &pending.point)? {
                    Ordering::Less => return self.generate(pending.partition, next),
                    // Use the real row's numeric type for the next step.
                    Ordering::Equal => group.previous = pending.point.clone(),
                    Ordering::Greater => (),
                }
            }
            return Ok(self.pending.take().map(|held| held.row));
        }
        if self.draining {
            while let Some(group) = self.groups.last() {
                check_interrupt()?;
                let next = match &self.bounds {
                    Bounds::Partition => break,
                    Bounds::Full => {
                        let next = self.step.advance(&group.previous)?;
                        if compare(&next, self.high.as_ref().expect("nonempty full range"))?
                            != Ordering::Greater
                        {
                            Some(next)
                        } else {
                            None
                        }
                    }
                    Bounds::Explicit(pair) => {
                        let next = if compare(&group.previous, &pair[0])? == Ordering::Less {
                            pair[0].clone()
                        } else {
                            self.step.advance(&group.previous)?
                        };
                        if compare(&next, &pair[1])? == Ordering::Less {
                            Some(next)
                        } else {
                            None
                        }
                    }
                };
                if let Some(next) = next {
                    return self.generate(self.groups.len() - 1, next);
                }
                self.groups.pop();
            }
            self.clear();
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_range_skips_the_first_occupied_grid_position() -> Result<()> {
        for positions in [vec![2], vec![2, 6], vec![1, 6], vec![3, 6]] {
            let spec = doc! {"field": "x", "partitionByFields": ["p"],
            "range": {"bounds": "full", "step": 2}};
            let [_, Stage::Densify(mut state)] = parse(&Bson::Document(spec), false)? else {
                panic!("expected a densification stage");
            };
            let mut observations = vec![(0, 1), (4, 1)];
            observations.extend(positions.iter().map(|&x| (x, 2)));
            observations.sort_unstable();
            let mut actual = Vec::new();
            let mut collect = |row: Value| {
                let get = |name| row.get(name).unwrap().scalar().unwrap().as_i32().unwrap();
                if get("p") == 2 {
                    actual.push((get("x"), row.get("source").is_some()));
                }
            };
            for &(x, p) in &observations {
                if let Some(row) =
                    state.push(Value::from_document(doc! {"x": x, "p": p, "source": true})?)?
                {
                    collect(row);
                }
                while let Some(row) = state.next()? {
                    collect(row);
                }
            }
            state.finish()?;
            while let Some(row) = state.next()? {
                collect(row);
            }
            let mut expected: Vec<_> = positions.iter().map(|&x| (x, true)).collect();
            for x in (0..=observations.last().unwrap().0).step_by(2) {
                if !positions.contains(&x) {
                    expected.push((x, false));
                }
            }
            actual.sort_unstable();
            expected.sort_unstable();
            assert_eq!(actual, expected);
        }
        Ok(())
    }
}
