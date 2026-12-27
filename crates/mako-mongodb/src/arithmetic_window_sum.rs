//! A sliding total can narrow again after a floating-point or decimal
//! input expires. Keep exceptional values out of the running expansion so
//! that removing an infinity or NaN can recover a finite result.
use super::{as_double, Binary, Decimal, Sum};
use crate::{error::Result, key::numeric_integer};
use bson::{Bson, Decimal128};

pub(crate) struct WindowSum {
    sum: Sum,
    count: i64,
    doubles: i64,
    decimals: i64,
    nan: i64,
    positive: i64,
    negative: i64,
}

pub(crate) fn nonfinite(value: &Bson) -> Option<f64> {
    match value {
        Bson::Double(n) if !n.is_finite() => Some(*n),
        Bson::Decimal128(n) => match (n.bytes()[15] >> 2) & 31 {
            31 => Some(f64::NAN),
            30 if n.bytes()[15] & 0x80 == 0 => Some(f64::INFINITY),
            30 => Some(f64::NEG_INFINITY),
            _ => None,
        },
        _ => None,
    }
}

fn integer(n: i64) -> Bson {
    i32::try_from(n).map_or(Bson::Int64(n), Bson::Int32)
}

impl WindowSum {
    pub fn new() -> Self {
        Self {
            sum: Sum::new(None),
            count: 0,
            doubles: 0,
            decimals: 0,
            nan: 0,
            positive: 0,
            negative: 0,
        }
    }

    pub fn change(&mut self, number: &Bson, insert: bool) {
        let step = if insert { 1 } else { -1 };
        match number {
            Bson::Int32(_) | Bson::Int64(_) => {}
            Bson::Double(_) => self.doubles += step,
            Bson::Decimal128(_) => self.decimals += step,
            _ => return,
        }
        self.count += step;
        if let Some(x) = nonfinite(number) {
            if x.is_nan() {
                self.nan += step;
            } else if x.is_sign_negative() {
                self.negative += step;
            } else {
                self.positive += step;
            }
        } else if insert {
            self.sum.add(number);
        } else {
            // Do not convert the integer minimum to f64 or overflow its
            // negation. Sum splits i64 inputs to preserve the low bits.
            let negative = match number {
                Bson::Int32(n) => integer(-i64::from(*n)),
                Bson::Int64(i64::MIN) => {
                    self.sum.add(&Bson::Int64(i64::MAX));
                    Bson::Int32(1)
                }
                Bson::Int64(n) => Bson::Int64(-n),
                Bson::Double(n) => Bson::Double(-n),
                Bson::Decimal128(n) => {
                    let mut bytes = n.bytes();
                    bytes[15] ^= 0x80;
                    Bson::Decimal128(Decimal128::from_bytes(bytes))
                }
                _ => unreachable!(),
            };
            self.sum.add(&negative);
        }
    }

    pub fn value(&self) -> Result<Bson> {
        let special = if self.nan > 0 || (self.negative > 0 && self.positive > 0) {
            Some(f64::NAN)
        } else if self.negative > 0 {
            Some(f64::NEG_INFINITY)
        } else if self.positive > 0 {
            Some(f64::INFINITY)
        } else {
            None
        };
        if let Some(number) = special {
            let value = Bson::Double(number);
            return Ok(if self.decimals > 0 {
                Bson::Decimal128(Decimal::from_bson(&value).encode())
            } else {
                value
            });
        }
        let sum = self.sum.value();
        Ok(match sum {
            Bson::Decimal128(_) if self.decimals == 0 => {
                if self.doubles == 0 {
                    if let Some(n) = numeric_integer(&sum)? {
                        return Ok(integer(n));
                    }
                }
                Bson::Double(as_double(&sum).unwrap())
            }
            Bson::Double(n) if self.doubles == 0 && n >= i64::MIN as f64 && n < i64::MAX as f64 => {
                integer(n.round() as i64)
            }
            Bson::Int64(n) => integer(n),
            value => value,
        })
    }

    pub fn mean(&self) -> Result<Bson> {
        if self.count == 0 {
            return Ok(Bson::Null);
        }
        let total = self.value()?;
        if nonfinite(&total).is_some() {
            return Ok(total);
        }
        Binary::Divide.apply(&total, &Bson::Int64(self.count), true)
    }
}
