//! Welford's online second moment and parallel merge for group spill records.
//! Numeric inputs are converted to doubles before updating the moments.
use crate::error::{Error, Result};
use bson::Bson;

#[derive(Default)]
pub(crate) struct StdDev {
    count: u64,
    mean: f64,
    squared: f64,
    classic: bool,
}

impl StdDev {
    pub fn new(classic: bool) -> Self {
        Self {
            classic,
            ..Self::default()
        }
    }

    fn add_moment(&self, previous: f64, next: f64) -> f64 {
        // The classic accumulator keeps the incoming NaN on addition. The
        // newer execution path keeps the existing NaN instead.
        if self.classic {
            float_op(next, previous, |a, b| a + b)
        } else {
            float_op(previous, next, |a, b| a + b)
        }
    }

    pub fn add(&mut self, value: &Bson) -> Result<()> {
        let value = match value {
            Bson::Int32(value) => f64::from(*value),
            Bson::Int64(value) => *value as f64,
            Bson::Double(value) => *value,
            Bson::Decimal128(value) => {
                let bits = u128::from_le_bytes(value.bytes());
                if bits >> 122 & 31 == 31 {
                    // Decimal NaN payloads do not survive conversion to double.
                    f64::from_bits(((bits >> 64) as u64 & (1 << 63)) | 0x7ff8_0000_0000_0000)
                } else {
                    value.to_string().parse::<f64>().expect("decimal number")
                }
            }
            _ => return Ok(()),
        };
        self.count = checked_count(self.count, 1)?;
        let delta = float_op(value, self.mean, |a, b| a - b);
        self.mean = self.add_moment(self.mean, delta / self.count as f64);
        let after = float_op(value, self.mean, |a, b| a - b);
        let product = float_op(delta, after, |a, b| a * b);
        self.squared = self.add_moment(self.squared, product);
        Ok(())
    }

    pub fn value(&self, sample: bool) -> Bson {
        let divisor = self.count.saturating_sub(u64::from(sample));
        if divisor == 0 {
            Bson::Null
        } else {
            Bson::Double((self.squared / divisor as f64).sqrt())
        }
    }

    pub fn partial(&self) -> Bson {
        Bson::Array(vec![
            Bson::Int64(self.count as i64),
            Bson::Double(self.mean),
            Bson::Double(self.squared),
        ])
    }

    pub fn merge(&mut self, partial: &Bson) -> Result<()> {
        let parts = partial
            .as_array()
            .expect("private standard deviation state");
        let count = parts[0].as_i64().unwrap() as u64;
        if count == 0 {
            return Ok(());
        }
        let mean = parts[1].as_f64().unwrap();
        let squared = parts[2].as_f64().unwrap();
        if self.count == 0 {
            self.count = count;
            self.mean = mean;
            self.squared = squared;
            return Ok(());
        }
        let combined = checked_count(self.count, count)?;
        let delta = float_op(mean, self.mean, |a, b| a - b);
        self.mean = self.add_moment(self.mean, delta * count as f64 / combined as f64);
        let correction = delta * delta * self.count as f64 * count as f64 / combined as f64;
        let extra = float_op(squared, correction, |a, b| a + b);
        self.squared = self.add_moment(self.squared, extra);
        self.count = combined;
        Ok(())
    }
}

fn checked_count(left: u64, right: u64) -> Result<u64> {
    left.checked_add(right)
        .ok_or_else(|| Error::new(15, "Overflow", "standard deviation input count overflow"))
}

// Preserve the first NaN operand, including its sign and payload. IEEE invalid
// operations produce the negative quiet NaN returned by the reference server.
fn float_op(left: f64, right: f64, operation: impl FnOnce(f64, f64) -> f64) -> f64 {
    if left.is_nan() || right.is_nan() {
        let nan = if left.is_nan() { left } else { right };
        f64::from_bits(nan.to_bits() | (1 << 51))
    } else {
        let value = operation(left, right);
        if value.is_nan() {
            f64::from_bits(0xfff8_0000_0000_0000)
        } else {
            value
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_deviation_preserves_reference_nan_signs_and_payloads() {
        let decode = |hex: &str| {
            let bytes: Vec<u8> = hex
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect();
            crate::codec::decode(&bytes).unwrap()
        };
        for (number, line) in include_str!("../tests/fixtures/group_stddev_nan.hex")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let parts: Vec<_> = line.split_whitespace().collect();
            let input = decode(parts[2]);
            let expected = decode(parts[3]);
            let mut state = StdDev::new(parts[0] == "1");
            for value in input.get_array("v").unwrap() {
                state.add(value).unwrap();
            }
            let actual = bson::doc! {"_id": Bson::Null, "n": state.value(parts[1] == "1")};
            assert_eq!(
                crate::codec::encode(&actual).unwrap(),
                crate::codec::encode(&expected).unwrap(),
                "reference case {number}"
            );
        }
    }

    #[test]
    fn standard_deviation_merges_empty_and_populated_partials() {
        for sample in [false, true] {
            let mut state = StdDev::default();
            state.merge(&StdDev::default().partial()).unwrap();
            assert_eq!(state.value(sample), Bson::Null);
            for start in [0, 10, 20, 30] {
                let mut run = StdDev::default();
                for index in start..start + 10 {
                    run.add(&Bson::Int64(1_000_000_000 + 3 * index)).unwrap();
                }
                state.merge(&run.partial()).unwrap();
                state.merge(&StdDev::default().partial()).unwrap();
            }
            let variance: f64 = if sample { 1230.0 } else { 1199.25 };
            assert_eq!(state.value(sample), Bson::Double(variance.sqrt()));
        }
    }
}
