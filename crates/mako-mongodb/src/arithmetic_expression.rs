//! Expression totals promote overflow and preserve date conversion boundaries.
use super::{as_double, Arithmetic, Decimal};
use crate::{
    error::{Error, Result},
    key,
};
use bson::Bson;

pub(crate) struct Total {
    operation: Arithmetic,
    widest: u8,
    integer: i64,
    double: f64,
    decimal: Option<Decimal>,
    date: bool,
}

impl Total {
    pub fn new(operation: Arithmetic) -> Self {
        let identity = i64::from(operation == Arithmetic::Multiply);
        Self {
            operation,
            widest: 0,
            integer: identity,
            double: identity as f64,
            decimal: None,
            date: false,
        }
    }

    pub fn add(&mut self, value: &Bson) -> Result<()> {
        let kind = match value {
            Bson::Int32(_) => 0,
            Bson::Int64(_) => 1,
            Bson::Double(_) => 2,
            Bson::Decimal128(_) => 3,
            Bson::DateTime(value) if self.operation == Arithmetic::Add => {
                if self.date {
                    return Err(Error::new(
                        16612,
                        "Location16612",
                        "only one date allowed in $add",
                    ));
                }
                let previous = self.value();
                self.integer = date_integer(&previous)?;
                self.date = true;
                self.integer = self
                    .integer
                    .checked_add(value.timestamp_millis())
                    .ok_or_else(date_overflow)?;
                return Ok(());
            }
            _ => {
                return Err(Error::new(
                    14,
                    "TypeMismatch",
                    "arithmetic expression requires numeric operands",
                ))
            }
        };
        if self.date {
            self.integer = self
                .integer
                .checked_add(date_integer(value)?)
                .ok_or_else(date_overflow)?;
            return Ok(());
        }
        let previous = self.widest;
        self.widest = self.widest.max(kind);
        if self.widest == 3 {
            let subtotal = self.decimal.take().unwrap_or_else(|| {
                Decimal::from_bson(&if previous == 2 {
                    Bson::Double(self.double)
                } else {
                    Bson::Int64(self.integer)
                })
            });
            self.decimal = Some(Decimal::calculate(
                subtotal,
                Decimal::from_bson(value),
                self.operation,
            ));
            return Ok(());
        }
        let floating = as_double(value).unwrap();
        if self.operation == Arithmetic::Multiply {
            // The floating product runs from the first operand, including
            // integer steps whose rounding becomes visible after promotion.
            self.double = binary(self.double, floating, self.operation);
        } else if self.widest == 2 {
            if previous != 2 {
                self.double = self.integer as f64;
            }
            self.double = binary(self.double, floating, self.operation);
        }
        if self.widest != 2 {
            let operand = match value {
                Bson::Int32(value) => i64::from(*value),
                Bson::Int64(value) => *value,
                _ => unreachable!(),
            };
            let integer = match self.operation {
                Arithmetic::Add => self.integer.checked_add(operand),
                Arithmetic::Multiply => self.integer.checked_mul(operand),
            };
            if let Some(integer) = integer {
                self.integer = integer;
            } else {
                self.widest = 2;
                if self.operation == Arithmetic::Add {
                    self.double = binary(self.integer as f64, floating, self.operation);
                }
            }
        }
        Ok(())
    }

    pub fn value(&self) -> Bson {
        if self.date {
            return Bson::DateTime(bson::DateTime::from_millis(self.integer));
        }
        match self.widest {
            0 => i32::try_from(self.integer)
                .map(Bson::Int32)
                .unwrap_or(Bson::Int64(self.integer)),
            1 => Bson::Int64(self.integer),
            2 => Bson::Double(self.double),
            3 => Bson::Decimal128(self.decimal.as_ref().unwrap().clone().encode()),
            _ => unreachable!(),
        }
    }
}

fn binary(left: f64, right: f64, operation: Arithmetic) -> f64 {
    if left.is_nan() || right.is_nan() {
        let value = if right.is_nan() { right } else { left };
        return f64::from_bits(value.to_bits() | (1u64 << 51));
    }
    let value = match operation {
        Arithmetic::Add => left + right,
        Arithmetic::Multiply => left * right,
    };
    if value.is_nan() {
        f64::from_bits(0xfff8_0000_0000_0000)
    } else {
        value
    }
}

pub(super) fn date_integer(value: &Bson) -> Result<i64> {
    match value {
        Bson::Int32(value) => Ok(i64::from(*value)),
        Bson::Int64(value) => Ok(*value),
        Bson::Double(value) if *value >= i64::MIN as f64 && *value < -(i64::MIN as f64) => {
            Ok(value.round() as i64)
        }
        Bson::Decimal128(_) => {
            let lower = Bson::Decimal128("-9223372036854775808.5".parse().unwrap());
            let upper = Bson::Decimal128("9223372036854775807.5".parse().unwrap());
            if key::compare_numbers(value, &lower)? == std::cmp::Ordering::Less
                || key::compare_numbers(value, &upper)? != std::cmp::Ordering::Less
            {
                return Err(date_overflow());
            }
            key::numeric_i64(value)?.ok_or_else(date_overflow)
        }
        _ => Err(date_overflow()),
    }
}

fn date_overflow() -> Error {
    Error::new(15, "Overflow", "date overflow")
}
