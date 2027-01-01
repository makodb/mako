//! Moving standard deviation for document windows with a finite lower bound.
//! The centered sum of squares changes by (n*x - sum)^2 / (n*n')
//! when count n becomes n'. Use the sign of the count change and
//! compensated summation to limit roundoff across removals.
use crate::{
    arithmetic::{as_double, Sum},
    expression_value::Value,
};
use bson::Bson;

pub(super) struct MovingDeviation {
    count: i64,
    nonfinite: i64,
    sum: Sum,
    squares: Sum,
}

impl MovingDeviation {
    pub fn new() -> Self {
        Self {
            count: 0,
            nonfinite: 0,
            sum: Sum::new(None),
            squares: Sum::new(None),
        }
    }

    pub(super) fn change(&mut self, input: &Value, insert: bool) {
        let change = if insert { 1 } else { -1 };
        let Some(number) = input.scalar() else {
            return;
        };
        let Some(x) = as_double(number) else {
            return;
        };
        let old = self.count;
        self.count += change;
        if self.count == 0 {
            self.nonfinite = 0;
            self.sum = Sum::new(None);
            self.squares = Sum::new(None);
        } else if !x.is_finite() {
            self.nonfinite += change;
        } else if old == 0 {
            self.sum.add(number);
        } else {
            let centered = old as f64 * x - as_double(&self.sum.value()).unwrap();
            let correction = centered * centered / (old as f64 * self.count as f64);
            self.sum.add(&Bson::Double(change as f64 * x));
            self.squares.add(&Bson::Double(change as f64 * correction));
        }
    }

    // The removable window exposes a BSON integer only for a singleton
    // population. Equal observations in a larger frame still yield a double.
    pub(super) fn window_value(&mut self, sample: bool) -> Bson {
        let value = self.value(sample);
        if self.count == 1 && matches!(value, Bson::Double(_)) {
            Bson::Int32(0)
        } else {
            value
        }
    }

    fn value(&mut self, sample: bool) -> Bson {
        let degrees = self.count - i64::from(sample);
        if degrees <= 0 || self.nonfinite != 0 {
            return Bson::Null;
        }
        let squared = as_double(&self.squares.value()).unwrap();
        if squared < 0.0 || self.count == 1 {
            self.squares = Sum::new(None);
            return Bson::Double(0.0);
        }
        Bson::Double((squared / degrees as f64).sqrt())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_deviation_returns_double_zero_for_one_observation() {
        let first = Value::from_bson(Bson::Int32(2)).unwrap();
        let last = Value::from_bson(Bson::Double(6.0)).unwrap();
        let mut state = MovingDeviation::new();
        assert_eq!(state.value(false), Bson::Null);
        state.change(&first, true);
        assert_eq!(state.value(true), Bson::Null);
        assert_eq!(state.value(false), Bson::Double(0.0));
        state.change(&last, true);
        assert_eq!(state.value(false), Bson::Double(2.0));
        state.change(&first, false);
        assert_eq!(state.value(false), Bson::Double(0.0));
        assert_eq!(state.value(true), Bson::Null);
        state.change(&last, false);
        assert_eq!(state.value(false), Bson::Null);
    }
}
