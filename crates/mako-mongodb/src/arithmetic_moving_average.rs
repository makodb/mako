//! Decimal128 recurrence for the $expMovingAvg window function.
use super::{as_double, Arithmetic, Decimal};
use bson::Bson;

pub(crate) struct MovingAverage {
    alpha: Decimal,
    complement: Decimal,
    current: Option<Decimal>,
    decimal_output: bool,
}

impl MovingAverage {
    pub fn from_period(n: i64) -> Self {
        // n + 1 can exceed the signed 64-bit range.
        let denominator =
            Decimal::calculate(Decimal::integer(n), Decimal::integer(1), Arithmetic::Add);
        Self::new(Decimal::integer(2).divide(denominator))
    }

    pub fn from_alpha(alpha: &bson::Decimal128) -> Self {
        Self::new(Decimal::decode(alpha))
    }

    fn new(alpha: Decimal) -> Self {
        let complement = Decimal::integer(1).subtract(alpha.clone());
        Self {
            alpha,
            complement,
            current: None,
            decimal_output: false,
        }
    }

    pub fn reset(&mut self) {
        self.current = None;
        self.decimal_output = false;
    }

    pub fn observe(&mut self, input: Option<&Bson>) -> Bson {
        if let Some(
            value @ (Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)),
        ) = input
        {
            self.decimal_output |= matches!(value, Bson::Decimal128(_));
            let observation = Decimal::from_bson(value);
            self.current = Some(match self.current.take() {
                None => observation,
                Some(previous) => {
                    let latest =
                        Decimal::calculate(observation, self.alpha.clone(), Arithmetic::Multiply);
                    let earlier =
                        Decimal::calculate(previous, self.complement.clone(), Arithmetic::Multiply);
                    Decimal::calculate(latest, earlier, Arithmetic::Add)
                }
            });
        }
        // The accumulator stays decimal even while emitting double results.
        let Some(current) = &self.current else {
            return Bson::Null;
        };
        let result = Bson::Decimal128(current.clone().encode());
        if self.decimal_output {
            result
        } else {
            Bson::Double(as_double(&result).unwrap())
        }
    }
}
