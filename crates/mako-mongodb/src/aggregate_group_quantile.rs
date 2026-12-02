//! Approximate group quantiles with bounded numeric summaries and spill merges.
use super::{super::error, selection::compatibility_sort};
use crate::{
    error::{Error, Result},
    expression::{Context, Expression},
    expression_value::{Data, Value},
};
use bson::Bson;

const COMPRESSION: usize = 2000;
const BUFFER: usize = 3 * COMPRESSION;

pub(super) fn parse(
    operand: &Bson,
    context: &Context,
    median: bool,
) -> Result<(Expression, Vec<f64>)> {
    let fields = operand.as_document().ok_or_else(|| {
        error(
            if median { 7436100 } else { 7429703 },
            "quantile specification must be an object",
        )
    })?;
    let (mut input, mut probabilities, mut method) = (None, None, false);
    for (name, value) in fields {
        match name.as_str() {
            "input" => input = Some(value),
            "p" if !median => probabilities = Some(value),
            "method" => match value {
                Bson::Null | Bson::Undefined => (),
                Bson::String(value) if value == "approximate" => method = true,
                Bson::String(_) => return Err(Error::bad_value("unknown percentile method")),
                _ => return Err(Error::new(14, "TypeMismatch", "method must be a string")),
            },
            _ => {
                return Err(Error::new(
                    40415,
                    "IDLUnknownField",
                    "unknown quantile field",
                ))
            }
        }
    }
    let missing = || {
        Error::new(
            40414,
            "IDLFailedToParse",
            "required quantile field is missing",
        )
    };
    let input = input.ok_or_else(missing)?;
    if !method || (!median && probabilities.is_none()) {
        return Err(missing());
    }
    let input = Expression::parse(input, context)?;
    if median {
        return Ok((input, vec![0.5]));
    }
    let value = match Expression::parse(probabilities.unwrap(), context)?.optimize()? {
        Expression::Constant(value) => value,
        Expression::Remove => return Err(error(7750301, "percentile p must be a nonempty array")),
        _ => return Err(error(7750300, "percentile p must be constant")),
    };
    let Data::Array(values) = value.data() else {
        return Err(error(7750301, "percentile p must be a nonempty array"));
    };
    if values.is_empty() {
        return Err(error(7750301, "percentile p must be a nonempty array"));
    }
    let probabilities = values
        .iter()
        .map(|value| {
            let number = value
                .scalar()
                .and_then(numeric)
                .ok_or_else(|| error(7750302, "percentile p elements must be numeric"))?;
            if !number.is_finite() || !(0.0..=1.0).contains(&number) {
                return Err(error(7750303, "percentile p must be between zero and one"));
            }
            Ok(number)
        })
        .collect::<Result<_>>()?;
    Ok((input, probabilities))
}

fn numeric(value: &Bson) -> Option<f64> {
    Some(match value {
        Bson::Int32(value) => f64::from(*value),
        Bson::Int64(value) => *value as f64,
        Bson::Double(value) => *value,
        Bson::Decimal128(value) => {
            if u128::from_le_bytes(value.bytes()) >> 122 & 31 == 31 {
                f64::NAN
            } else {
                value.to_string().parse().expect("decimal number")
            }
        }
        _ => return None,
    })
}

pub(in crate::aggregate::grouping) struct Quantiles {
    digest: Digest,
    probabilities: Vec<f64>,
    median: bool,
}

impl Quantiles {
    pub fn new(probabilities: &[f64], median: bool) -> Self {
        Self {
            digest: Digest::new(),
            probabilities: probabilities.to_vec(),
            median,
        }
    }

    pub fn memory(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.probabilities.capacity() * std::mem::size_of::<f64>()
            + self.digest.pending.capacity() * std::mem::size_of::<f64>()
            + self.digest.cells.capacity() * std::mem::size_of::<Cell>()
    }

    pub fn add(&mut self, value: Option<&Value>) -> Result<()> {
        if let Some(value) = value.and_then(Value::scalar).and_then(numeric) {
            if value == f64::NEG_INFINITY {
                self.digest.negative = count(self.digest.negative, 1)?;
            } else if value == f64::INFINITY {
                self.digest.positive = count(self.digest.positive, 1)?;
            } else if !value.is_nan() {
                self.digest.pending.push(value);
                if self.digest.pending.len() == BUFFER {
                    self.digest.flush()?;
                }
            }
        }
        Ok(())
    }

    pub fn value(mut self) -> Result<Value> {
        self.digest.flush()?;
        let values = self
            .probabilities
            .iter()
            .map(|p| Value::from_bson(self.digest.quantile(*p).map_or(Bson::Null, Bson::Double)))
            .collect::<Result<Vec<_>>>()?;
        Ok(if self.median {
            values.into_iter().next().unwrap()
        } else {
            Value::array(values)
        })
    }

    pub fn partial(&self) -> Result<Value> {
        let mut digest = self.digest.clone();
        digest.flush()?;
        Value::from_bson(Bson::Array(vec![
            Bson::Int64(digest.negative as i64),
            Bson::Int64(digest.positive as i64),
            Bson::Double(digest.low),
            Bson::Double(digest.high),
            Bson::Array(
                digest
                    .cells
                    .into_iter()
                    .map(|cell| {
                        Bson::Array(vec![Bson::Double(cell.weight), Bson::Double(cell.mean)])
                    })
                    .collect(),
            ),
        ]))
    }

    pub fn merge(&mut self, partial: &Value) -> Result<()> {
        let Data::Array(parts) = partial.data() else {
            unreachable!("private quantile partial state")
        };
        let number = |i: usize| parts[i].scalar().unwrap().as_f64().unwrap();
        let digest = &mut self.digest;
        digest.flush()?;
        digest.negative = count(
            digest.negative,
            parts[0].scalar().unwrap().as_i64().unwrap() as u64,
        )?;
        digest.positive = count(
            digest.positive,
            parts[1].scalar().unwrap().as_i64().unwrap() as u64,
        )?;
        if number(2) < digest.low {
            digest.low = number(2);
        }
        if number(3) > digest.high {
            digest.high = number(3);
        }
        let Data::Array(cells) = parts[4].data() else {
            unreachable!("private quantile centroids")
        };
        let cells = cells
            .iter()
            .map(|value| {
                let Data::Array(pair) = value.data() else {
                    unreachable!("private quantile centroid")
                };
                Cell {
                    weight: pair[0].scalar().unwrap().as_f64().unwrap(),
                    mean: pair[1].scalar().unwrap().as_f64().unwrap(),
                }
            })
            .collect::<Vec<_>>();
        for cell in &cells {
            digest.finite = count(digest.finite, cell.weight as u64)?;
        }
        digest.combine(cells, false);
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Cell {
    weight: f64,
    mean: f64,
}

impl Cell {
    fn absorb(&mut self, next: Self, sample: bool) {
        let combined = self.weight + next.weight;
        if sample {
            self.mean += (next.mean - self.mean) / combined;
        } else if next.weight < self.weight {
            self.mean += (next.mean - self.mean) * (next.weight / combined);
        } else {
            self.mean = next.mean + (self.mean - next.mean) * (self.weight / combined);
        }
        self.weight = combined;
    }
}

#[derive(Clone)]
struct Digest {
    cells: Vec<Cell>,
    pending: Vec<f64>,
    finite: u64,
    negative: u64,
    positive: u64,
    low: f64,
    high: f64,
}

impl Digest {
    fn new() -> Self {
        Self {
            cells: Vec::new(),
            pending: Vec::new(),
            finite: 0,
            negative: 0,
            positive: 0,
            // These initial extrema are observable at p=0/1 in the reference,
            // including groups containing only infinities or negative values.
            low: f64::MAX,
            high: f64::MIN_POSITIVE,
        }
    }

    fn flush(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        compatibility_sort(&mut self.pending, &|left, right| {
            Ok(left.partial_cmp(right).unwrap())
        })?;
        self.finite = count(self.finite, self.pending.len() as u64)?;
        if self.pending[0] < self.low {
            self.low = self.pending[0];
        }
        if *self.pending.last().unwrap() > self.high {
            self.high = *self.pending.last().unwrap();
        }
        let cells = self
            .pending
            .drain(..)
            .map(|mean| Cell { weight: 1.0, mean })
            .collect();
        self.combine(cells, true);
        Ok(())
    }

    fn combine(&mut self, incoming: Vec<Cell>, samples: bool) {
        if incoming.is_empty() {
            return;
        }
        let mut previous = std::mem::take(&mut self.cells).into_iter().peekable();
        let mut incoming = incoming.into_iter().peekable();
        let mut output = Vec::with_capacity((previous.len() + incoming.len()).min(2 * COMPRESSION));
        let mut represented = 0.0;
        let total = self.finite as f64;
        // Merge the two ordered streams, closing the current centroid when
        // either stream ends before compacting the remaining tail.
        while previous.peek().is_some() && incoming.peek().is_some() {
            let mut current = if previous.peek().unwrap().mean > incoming.peek().unwrap().mean {
                incoming.next().unwrap()
            } else {
                previous.next().unwrap()
            };
            let maximum = total * limit(represented / total);
            while let (Some(old), Some(new)) = (previous.peek(), incoming.peek()) {
                let take_new = old.mean > new.mean;
                let next = if take_new { new } else { old };
                if represented + current.weight + next.weight > maximum {
                    break;
                }
                let next = if take_new {
                    incoming.next().unwrap()
                } else {
                    previous.next().unwrap()
                };
                current.absorb(next, take_new && samples);
            }
            represented += current.weight;
            output.push(current);
        }
        for (mut tail, samples) in [(previous, false), (incoming, samples)] {
            while let Some(mut current) = tail.next() {
                let maximum = total * limit(represented / total);
                while let Some(next) = tail.peek() {
                    if represented + current.weight + next.weight > maximum {
                        break;
                    }
                    current.absorb(tail.next().unwrap(), samples);
                }
                represented += current.weight;
                output.push(current);
            }
        }
        output.shrink_to_fit();
        self.cells = output;
    }

    fn quantile(&self, p: f64) -> Option<f64> {
        let total = self.finite as f64 + self.negative as f64 + self.positive as f64;
        if total == 0.0 {
            return None;
        }
        if p <= 0.0 {
            return Some(if self.negative > 0 {
                f64::NEG_INFINITY
            } else {
                self.low
            });
        }
        if p >= 1.0 {
            return Some(if self.positive > 0 {
                f64::INFINITY
            } else {
                self.high
            });
        }
        let rank = (p * total).ceil().max(1.0) - 1.0;
        if rank < self.negative as f64 {
            return Some(f64::NEG_INFINITY);
        }
        let rank = rank - self.negative as f64;
        if rank >= self.finite as f64 {
            return Some(f64::INFINITY);
        }
        let mut end = 0.0;
        for (index, cell) in self.cells.iter().enumerate() {
            end += cell.weight;
            if end <= rank {
                continue;
            }
            if cell.weight == 1.0 {
                return Some(cell.mean);
            }
            let (left, right, weight, offset) = if end - rank >= cell.weight / 2.0 {
                let before = index.checked_sub(1).map(|i| self.cells[i]);
                let preceding = before.map_or(0.0, |value| value.weight);
                (
                    before.map_or(self.low, |value| value.mean),
                    cell.mean,
                    preceding + cell.weight,
                    preceding + 2.0 * cell.weight - 2.0 * (end - 1.0 - rank),
                )
            } else {
                let after = self.cells.get(index + 1);
                (
                    cell.mean,
                    after.map_or(self.high, |value| value.mean),
                    cell.weight + after.map_or(0.0, |value| value.weight),
                    cell.weight - 2.0 * (end - 1.0 - rank),
                )
            };
            let result = left + (right - left) * (offset / weight);
            return Some(if result > right { right } else { result });
        }
        unreachable!("quantile rank belongs to a retained centroid")
    }
}

fn limit(q: f64) -> f64 {
    let delta = COMPRESSION as f64;
    let coefficient = delta * (1.0 / 2.0_f64.sqrt());
    let scaled = if q <= 0.5 {
        coefficient * q.sqrt()
    } else {
        delta - coefficient * (1.0 - q).sqrt()
    };
    let next = (scaled + 1.0) / delta;
    if next <= 0.5 {
        2.0 * next * next
    } else {
        1.0 - 2.0 * (1.0 - next) * (1.0 - next)
    }
}

fn count(left: u64, right: u64) -> Result<u64> {
    left.checked_add(right)
        .filter(|value| *value <= i64::MAX as u64)
        .ok_or_else(|| Error::new(15, "Overflow", "quantile input count overflow"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_summary_stays_bounded_and_preserves_weight() {
        let mut quantiles = Quantiles::new(&[0.0, 0.5, 1.0], false);
        for index in 0..120000 {
            let value = Value::from_bson(Bson::Double((index * 37 % 120000) as f64)).unwrap();
            quantiles.add(Some(&value)).unwrap();
            assert!(quantiles.digest.pending.len() < BUFFER);
            assert!(quantiles.digest.cells.len() <= 2 * COMPRESSION);
            assert!(quantiles.memory() < 256 * 1024);
        }
        quantiles.digest.flush().unwrap();
        let weight: f64 = quantiles.digest.cells.iter().map(|cell| cell.weight).sum();
        assert_eq!(weight, 120000.0);
        assert_eq!(quantiles.digest.quantile(0.0), Some(0.0));
        assert_eq!(quantiles.digest.quantile(1.0), Some(119999.0));
        assert!((quantiles.digest.quantile(0.5).unwrap() - 59999.5).abs() < 120.0);
    }
}
