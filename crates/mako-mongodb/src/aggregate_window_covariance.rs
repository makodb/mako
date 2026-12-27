//! Online covariance. Adding (x,y) changes the centered cross product
//! by (x - old mean x) * (y - new mean y). For removal, reverse which
//! mean includes the observation. Each operation preserves BSON promotion.
use crate::{
    arithmetic::{cast_decimal, nonfinite, Arithmetic, Binary, Total, WindowSum},
    error::Result,
    expression_value::{Data, Value},
};
use bson::Bson;

pub(super) struct Covariance {
    count: i64,
    x: WindowSum,
    y: WindowSum,
    cross: WindowSum,
}

// A nonfinite pair affects the cross product but does not supply a
// sample to either mean. Opposite infinities contribute one NaN.
fn exceptional(x: &Bson, y: &Bson) -> Option<Bson> {
    let n = match (nonfinite(x), nonfinite(y)) {
        (None, None) => return None,
        (Some(n), None) | (None, Some(n)) => n,
        (Some(a), Some(b)) if a == b => a,
        _ => f64::NAN,
    };
    let result = Bson::Double(n);
    let decimal = [x, y]
        .iter()
        .any(|v| matches!(v, Bson::Decimal128(_)) && !nonfinite(v).is_some_and(f64::is_nan));
    Some(if decimal {
        Bson::Decimal128(cast_decimal(&result))
    } else {
        result
    })
}

impl Covariance {
    pub(super) fn new() -> Self {
        Self {
            count: 0,
            x: WindowSum::new(),
            y: WindowSum::new(),
            cross: WindowSum::new(),
        }
    }

    pub(super) fn change(&mut self, input: &Value, insert: bool) -> Result<()> {
        let Data::Array(pair) = input.data() else {
            return Ok(());
        };
        let [first, second] = pair.as_slice() else {
            return Ok(());
        };
        let (Some(x), Some(y)) = (super::numeric(first), super::numeric(second)) else {
            return Ok(());
        };
        if let Some(value) = exceptional(x, y) {
            self.cross.change(&value, insert);
            return Ok(());
        }
        self.count += if insert { 1 } else { -1 };
        if self.count == 0 {
            *self = Self::new();
            return Ok(());
        }
        if insert && self.count == 1 {
            self.x.change(x, true);
            self.y.change(y, true);
            return Ok(());
        }

        if !insert {
            self.x.change(x, false);
        }
        let dx = Binary::Subtract.apply(x, &self.x.mean()?, true)?;
        if insert {
            self.x.change(x, true);
            self.y.change(y, true);
        }
        let dy = Binary::Subtract.apply(y, &self.y.mean()?, true)?;
        let mut delta = Total::new(Arithmetic::Multiply);
        delta.add(&dx)?;
        delta.add(&dy)?;
        self.cross.change(&delta.value(), insert);
        if !insert {
            self.y.change(y, false);
        }
        Ok(())
    }

    pub(super) fn value(&self, sample: bool) -> Result<Bson> {
        let divisor = self.count - i64::from(sample);
        if divisor <= 0 {
            return Ok(Bson::Null);
        }
        if self.count == 1 {
            return Ok(Bson::Double(0.0));
        }
        Binary::Divide.apply(&self.cross.value()?, &Bson::Double(divisor as f64), true)
    }
}
