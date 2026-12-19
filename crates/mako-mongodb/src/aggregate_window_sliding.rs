//! Window functions that add incoming rows before removing outgoing rows.
//! The order affects floating-point rounding and equal-value representatives.
use super::{covariance::Covariance, deviation::MovingDeviation, ordered::Ordered};
use crate::{
    arithmetic::WindowSum, error::Result, expression_value::Value, session_cache::check_interrupt,
};

pub(super) enum Sliding {
    Ordered(Ordered),
    Sum {
        total: WindowSum,
        previous: Option<bson::Bson>,
        average: bool,
    },
    Deviation {
        state: MovingDeviation,
        sample: bool,
    },
    Covariance {
        state: Box<Covariance>,
        sample: bool,
    },
}

impl Sliding {
    pub(super) fn covariance(sample: bool) -> Self {
        Self::Covariance {
            state: Box::new(Covariance::new()),
            sample,
        }
    }

    pub(super) fn moving(operator: &str, probabilities: Option<&[f64]>) -> Option<Self> {
        Some(match operator {
            "$sum" | "$avg" => Self::Sum {
                total: WindowSum::new(),
                previous: None,
                average: operator == "$avg",
            },
            "$stdDevPop" | "$stdDevSamp" => Self::Deviation {
                state: MovingDeviation::new(),
                sample: operator == "$stdDevSamp",
            },
            "$addToSet" => Self::Ordered(Ordered::Set(Vec::new())),
            "$percentile" | "$median" => Self::Ordered(Ordered::quantiles(
                probabilities.unwrap(),
                operator == "$median",
            )),
            _ => return None,
        })
    }

    pub(super) fn entry_size(&self) -> usize {
        match self {
            Self::Ordered(values) => values.entry_size(),
            _ => 0,
        }
    }

    pub(super) fn clear(&mut self) {
        match self {
            Self::Ordered(values) => values.clear(),
            Self::Sum {
                total, previous, ..
            } => {
                *total = WindowSum::new();
                *previous = None;
            }
            Self::Deviation { state, .. } => *state = MovingDeviation::new(),
            Self::Covariance { state, .. } => **state = Covariance::new(),
        }
    }

    pub(super) fn change(&mut self, value: &Value, insert: bool) -> Result<()> {
        match self {
            Self::Ordered(values) => values.change(value, insert)?,
            Self::Sum { total, .. } => {
                if let Some(number) = value.scalar() {
                    total.change(number, insert);
                }
            }
            Self::Deviation { state, .. } => state.change(value, insert),
            Self::Covariance { state, .. } => state.change(value, insert)?,
        }
        Ok(())
    }

    pub(super) fn value(&mut self) -> Result<Value> {
        Value::from_bson(match self {
            Self::Ordered(values) => return values.value(),
            Self::Sum { total, average, .. } => {
                if *average {
                    total.mean()?
                } else {
                    total.value()?
                }
            }
            Self::Deviation { state, sample } => state.value(*sample),
            Self::Covariance { state, sample } => state.value(*sample)?,
        })
    }

    pub(super) fn current(&mut self, value: Option<&Value>) -> Result<Value> {
        if let Some(value) = value {
            self.change(value, true)?;
        }
        // A one-row sum retains its promotion and rounding history. Hold
        // only the last contributing number, never a row or an array.
        if let Self::Sum {
            total, previous, ..
        } = self
        {
            if let Some(old) = previous.take() {
                total.change(&old, false);
            }
            *previous = value.and_then(super::numeric).cloned();
            return self.value();
        }
        let result = self.value()?;
        self.clear();
        Ok(result)
    }

    pub(super) fn update(
        &mut self,
        removed: &[Option<Value>],
        added: &[Option<Value>],
    ) -> Result<Value> {
        for (values, insert) in [(added, true), (removed, false)] {
            for value in values.iter().flatten() {
                check_interrupt()?;
                self.change(value, insert)?;
            }
        }
        self.value()
    }
}
