//! Aggregation sums retain a two-component floating-point expansion and a
//! separate Decimal128 total. Integer input is split before conversion so its
//! low bits survive cancellation. The expansion uses the standard Fast2Sum and
//! 2Sum error-free transforms (Dekker/Knuth); double output uses its high part.
use super::{Arithmetic, Decimal};
use bson::Bson;

pub(crate) struct Sum {
    high: f64,
    low: f64,
    ordinary: f64,
    widest: u8,
    decimal: Option<bson::Decimal128>,
    constant: Option<Bson>,
}

impl Sum {
    pub fn new(constant: Option<&Bson>) -> Self {
        Self {
            high: 0.0,
            low: 0.0,
            ordinary: 0.0,
            widest: 0,
            decimal: None,
            constant: match constant {
                Some(Bson::Int32(_)) => Some(Bson::Int32(0)),
                Some(Bson::Int64(_)) => Some(Bson::Int64(0)),
                Some(Bson::Double(_)) => Some(Bson::Double(0.0)),
                _ => None,
            },
        }
    }

    /// Returns whether the input contributed to the numeric count for $avg.
    pub fn add(&mut self, value: &Bson) -> bool {
        let width = match value {
            Bson::Int32(_) => 0,
            Bson::Int64(_) => 1,
            Bson::Double(_) => 2,
            Bson::Decimal128(_) => 3,
            _ => return false,
        };
        if let Some(total) = self.constant.take() {
            self.constant = Some(constant_add(total, value));
            return true;
        }
        self.widest = self.widest.max(width);
        match value {
            Bson::Int32(value) => self.add_double(f64::from(*value)),
            Bson::Int64(value) => {
                let upper = (*value / (1i64 << 32)) * (1i64 << 32);
                self.add_double((*value - upper) as f64);
                self.add_double(upper as f64);
            }
            Bson::Double(value) => self.add_double(*value),
            Bson::Decimal128(value) => {
                let previous = self
                    .decimal
                    .as_ref()
                    .map_or_else(|| Decimal::integer(0), Decimal::decode);
                self.decimal = Some(
                    Decimal::calculate(previous, Decimal::decode(value), Arithmetic::Add).encode(),
                );
            }
            _ => unreachable!(),
        }
        true
    }

    fn add_double(&mut self, value: f64) {
        self.ordinary = float_add(self.ordinary, value);
        let corrected = value + self.low;
        let residual = self.low - (corrected - value);
        let sum = self.high + corrected;
        let recovered_high = sum - corrected;
        let recovered_input = sum - recovered_high;
        self.low = residual + ((self.high - recovered_high) + (corrected - recovered_input));
        self.high = sum;
    }

    fn double(&self) -> f64 {
        if self.high.is_nan() {
            self.ordinary
        } else {
            self.high
        }
    }

    fn integer(&self) -> Option<i64> {
        // Integer-only expansions have integral components. i128 lets us
        // reconstruct values adjacent to 2^63 without an overflowing cast.
        if !self.high.is_finite() || self.high.abs() > (1u64 << 63) as f64 {
            return None;
        }
        i64::try_from((self.high as i128) + (self.low as i128)).ok()
    }

    fn decimal(&self) -> Decimal {
        let from_double = |value: f64| {
            if value.is_finite() && value != 0.0 {
                Decimal::double(value, 34)
            } else {
                Decimal::from_bson(&Bson::Double(value))
            }
        };
        let binary = if self.high.is_finite() {
            Decimal::calculate(
                from_double(self.high),
                from_double(self.low),
                Arithmetic::Add,
            )
        } else {
            from_double(self.ordinary)
        };
        Decimal::calculate(
            self.decimal
                .as_ref()
                .map_or_else(|| Decimal::integer(0), Decimal::decode),
            binary,
            Arithmetic::Add,
        )
    }

    pub fn value(&self) -> Bson {
        if let Some(value) = &self.constant {
            return value.clone();
        }
        if self.widest == 3 {
            return Bson::Decimal128(self.decimal().encode());
        }
        if self.widest < 2 {
            if let Some(value) = self.integer() {
                if self.widest == 0 {
                    if let Ok(value) = i32::try_from(value) {
                        return Bson::Int32(value);
                    }
                }
                return Bson::Int64(value);
            }
        }
        Bson::Double(self.double())
    }

    pub fn average(&self, count: u64, classic: bool) -> Bson {
        if count == 0 {
            return Bson::Null;
        }
        if self.widest == 3 {
            Bson::Decimal128(self.decimal().divide_count(count).encode())
        } else {
            let sum = if !classic && self.widest < 2 {
                self.integer()
                    .map_or_else(|| self.double(), |value| value as f64)
            } else {
                self.double()
            };
            Bson::Double(sum / count as f64)
        }
    }

    /// Spill state keeps both binary components; rounding to a final BSON
    /// number here would discard information needed by later partial sums.
    pub fn partial(&self) -> Bson {
        if let Some(value) = &self.constant {
            let mut expanded = Self::new(None);
            expanded.add(value);
            return expanded.partial();
        }
        Bson::Array(vec![
            Bson::Int32(i32::from(self.widest)),
            Bson::Double(self.double()),
            Bson::Double(if self.high.is_nan() { 0.0 } else { self.low }),
            self.decimal.map_or(Bson::Null, Bson::Decimal128),
        ])
    }

    pub fn merge(&mut self, partial: &Bson) {
        if let Some(value) = self.constant.take() {
            self.add(&value);
        }
        let Bson::Array(parts) = partial else {
            unreachable!("private sum spill state")
        };
        self.widest = self.widest.max(parts[0].as_i32().unwrap() as u8);
        let high = parts[1].as_f64().unwrap();
        let low = parts[2].as_f64().unwrap();
        self.add_double(high);
        if high.is_finite() || !low.is_nan() {
            self.add_double(low);
        }
        self.add(&parts[3]);
    }
}

impl Decimal {
    fn divide_count(self, count: u64) -> Self {
        use num_bigint::BigUint;
        let Self::Finite {
            negative,
            coefficient,
            exponent,
        } = self
        else {
            return self;
        };
        let divisor = BigUint::from(count);
        if &coefficient % &divisor == BigUint::from(0u8) {
            return Self::rounded(negative, coefficient / divisor, exponent);
        }
        let digits = coefficient.to_str_radix(10).len() as i32;
        let denominator_digits = divisor.to_str_radix(10).len() as i32;
        let mut scale = (34 + denominator_digits - digits).max(0);
        // Compute one extra digit only when the estimate was one too small.
        let mut numerator = coefficient * super::power(scale);
        if &numerator / &divisor < super::power(33) {
            numerator *= 10u8;
            scale += 1;
        }
        let quotient = &numerator / &divisor;
        if quotient >= super::power(34) {
            numerator /= 10u8;
            scale -= 1;
        }
        // Round at the final Decimal128 exponent, including subnormal values.
        let discarded = (-6176 - (exponent - scale)).max(0);
        let denominator = divisor * super::power(discarded);
        let remainder = &numerator % &denominator;
        let mut quotient = &numerator / &denominator;
        let twice = &remainder << 1usize;
        if twice > denominator || (twice == denominator && quotient.bit(0)) {
            quotient += 1u8;
        }
        let mut result_exponent = exponent - scale + discarded;
        if remainder == BigUint::from(0u8) {
            while result_exponent < exponent && &quotient % 10u8 == BigUint::from(0u8) {
                quotient /= 10u8;
                result_exponent += 1;
            }
        }
        Self::rounded(negative, quotient, result_exponent)
    }
}

fn float_add(left: f64, right: f64) -> f64 {
    if left.is_nan() || right.is_nan() {
        let bits = if right.is_nan() {
            right.to_bits()
        } else {
            left.to_bits()
        };
        f64::from_bits(bits | (1u64 << 51))
    } else {
        let value = left + right;
        if value.is_nan() {
            f64::from_bits(0xfff8_0000_0000_0000)
        } else {
            value
        }
    }
}

fn constant_add(total: Bson, input: &Bson) -> Bson {
    let double = |value: &Bson| match value {
        Bson::Int32(value) => f64::from(*value),
        Bson::Int64(value) => *value as f64,
        Bson::Double(value) => *value,
        _ => unreachable!("constant sum operand retains its numeric type"),
    };
    let pair = match (&total, input) {
        (Bson::Int32(left), Bson::Int32(right)) => {
            let sum = i64::from(*left) + i64::from(*right);
            return i32::try_from(sum).map_or(Bson::Int64(sum), Bson::Int32);
        }
        (Bson::Int64(left), Bson::Int32(right)) => Some((*left, i64::from(*right))),
        (Bson::Int64(left), Bson::Int64(right)) => Some((*left, *right)),
        _ => None,
    };
    if let Some((left, right)) = pair {
        if let Some(sum) = left.checked_add(right) {
            return Bson::Int64(sum);
        }
    }
    Bson::Double(float_add(double(&total), double(input)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nan_signs_and_payloads_match_reference_including_decimal_conversion() {
        let decode = |value: &str| {
            let bytes: Vec<u8> = value
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect();
            crate::codec::decode(&bytes).unwrap()
        };
        for (number, line) in include_str!("../tests/fixtures/group_numeric_nan.hex")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let parts: Vec<_> = line.split_whitespace().collect();
            let input = decode(parts[1]);
            let expected = decode(parts[2]);
            let mut sum = Sum::new(None);
            for value in input.get_array("v").unwrap() {
                sum.add(value);
            }
            let actual = bson::doc! {"_id": Bson::Null, "n": sum.value()};
            assert_eq!(
                crate::codec::encode(&actual).unwrap(),
                crate::codec::encode(&expected).unwrap(),
                "reference case {number}"
            );
        }
    }

    #[test]
    fn sums_keep_integer_low_bits_and_decimal_conversion_precision() {
        let mut sum = Sum::new(None);
        for value in [
            Bson::Int64(i64::MAX),
            Bson::Int32(1),
            Bson::Int64(-i64::MAX),
        ] {
            sum.add(&value);
        }
        assert_eq!(sum.value(), Bson::Int64(1));
        assert_eq!(sum.average(3, false), Bson::Double(1.0 / 3.0));
        assert_eq!(sum.average(3, true), Bson::Double(0.0));
        let mut sum = Sum::new(None);
        for value in [Bson::Decimal128("1.1".parse().unwrap()), Bson::Double(0.1)] {
            sum.add(&value);
        }
        assert_eq!(
            sum.value(),
            Bson::Decimal128("1.200000000000000005551115123125783".parse().unwrap())
        );
        let mut merged = Sum::new(None);
        merged.merge(&sum.partial());
        assert_eq!(merged.value(), sum.value());
        let mut sum = Sum::new(None);
        sum.add(&Bson::Int64(i64::MIN));
        sum.add(&Bson::Decimal128("-0.00".parse().unwrap()));
        assert_eq!(
            sum.value(),
            Bson::Decimal128("-9223372036854775808.00".parse().unwrap())
        );
    }
}
