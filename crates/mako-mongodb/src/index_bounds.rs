//! Normalized unions of inclusive or exclusive ordered BSON intervals.
use std::cmp::Ordering;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Endpoint {
    pub key: Arc<[u8]>,
    pub inclusive: bool,
}

impl Endpoint {
    pub fn new(key: impl Into<Arc<[u8]>>, inclusive: bool) -> Self {
        Self {
            key: key.into(),
            inclusive,
        }
    }

    fn inverted(&self) -> Self {
        Self {
            key: self.key.clone(),
            inclusive: !self.inclusive,
        }
    }

    fn lower_cmp(&self, other: &Self) -> Ordering {
        self.key
            .cmp(&other.key)
            .then_with(|| other.inclusive.cmp(&self.inclusive))
    }

    fn upper_cmp(&self, other: &Self) -> Ordering {
        self.key
            .cmp(&other.key)
            .then_with(|| self.inclusive.cmp(&other.inclusive))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Interval {
    pub lower: Endpoint,
    pub upper: Endpoint,
}

impl Interval {
    pub fn all() -> Self {
        // The ordered-key type tags for MinKey and MaxKey delimit every value.
        Self {
            lower: Endpoint::new(vec![1], true),
            upper: Endpoint::new(vec![129], true),
        }
    }

    fn valid(&self) -> bool {
        self.lower.key < self.upper.key
            || (self.lower.key == self.upper.key && self.lower.inclusive && self.upper.inclusive)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Bounds {
    pub intervals: Vec<Interval>,
}

impl Bounds {
    pub fn is_point(&self) -> bool {
        matches!(self.intervals.as_slice(), [interval]
            if interval.lower.inclusive && interval.upper.inclusive
                && interval.lower.key == interval.upper.key)
    }

    pub fn empty() -> Self {
        Self {
            intervals: Vec::new(),
        }
    }

    pub fn all() -> Self {
        Self {
            intervals: vec![Interval::all()],
        }
    }

    pub fn point(key: Vec<u8>) -> Self {
        let end = Endpoint::new(key, true);
        Self::range(end.clone(), end)
    }

    pub fn range(lower: Endpoint, upper: Endpoint) -> Self {
        let interval = Interval { lower, upper };
        Self {
            intervals: if interval.valid() {
                vec![interval]
            } else {
                Vec::new()
            },
        }
    }

    pub fn union(mut self, other: Self) -> Self {
        // Physical scans often append hundreds of ordered, disjoint cells.
        // They are already normalized when their endpoints do not touch.
        if let Some((last, first)) = self.intervals.last().zip(other.intervals.first()) {
            if last.upper.key < first.lower.key {
                self.intervals.extend(other.intervals);
                return self;
            }
        } else if self.intervals.is_empty() {
            return other;
        } else {
            return self;
        }
        self.intervals.extend(other.intervals);
        self.normalized()
    }

    pub(crate) fn union_all(bounds: impl IntoIterator<Item = Self>) -> Self {
        let intervals = bounds
            .into_iter()
            .flat_map(|bounds| bounds.intervals)
            .collect();
        Self { intervals }.normalized()
    }

    fn normalized(mut self) -> Self {
        self.intervals
            .sort_unstable_by(|a, b| a.lower.lower_cmp(&b.lower));
        let mut merged: Vec<Interval> = Vec::with_capacity(self.intervals.len());
        for interval in self.intervals {
            if let Some(last) = merged.last_mut() {
                let touching = interval.lower.key == last.upper.key
                    && (interval.lower.inclusive || last.upper.inclusive);
                if interval.lower.key < last.upper.key || touching {
                    if interval.upper.upper_cmp(&last.upper) == Ordering::Greater {
                        last.upper = interval.upper;
                    }
                    continue;
                }
            }
            merged.push(interval);
        }
        Self { intervals: merged }
    }

    pub fn intersect(&self, other: &Self) -> Self {
        let (mut left, mut right) = (0, 0);
        let mut intervals = Vec::new();
        while let (Some(a), Some(b)) = (self.intervals.get(left), other.intervals.get(right)) {
            let lower = if a.lower.lower_cmp(&b.lower) == Ordering::Greater {
                &a.lower
            } else {
                &b.lower
            };
            let upper = if a.upper.upper_cmp(&b.upper) == Ordering::Less {
                &a.upper
            } else {
                &b.upper
            };
            let interval = Interval {
                lower: lower.clone(),
                upper: upper.clone(),
            };
            if interval.valid() {
                intervals.push(interval);
            }
            match a.upper.upper_cmp(&b.upper) {
                Ordering::Less => left += 1,
                Ordering::Greater => right += 1,
                Ordering::Equal => {
                    left += 1;
                    right += 1;
                }
            }
        }
        Self { intervals }
    }

    pub fn complement(&self) -> Self {
        let all = Self::all();
        let mut lower = all.intervals[0].lower.clone();
        let mut intervals = Vec::new();
        for interval in &self.intervals {
            let gap = Interval {
                lower,
                upper: interval.lower.inverted(),
            };
            if gap.valid() {
                intervals.push(gap);
            }
            lower = interval.upper.inverted();
        }
        let gap = Interval {
            lower,
            upper: all.intervals[0].upper.clone(),
        };
        if gap.valid() {
            intervals.push(gap);
        }
        Self { intervals }.intersect(&all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contains(bounds: &Bounds, key: &[u8]) -> bool {
        bounds.intervals.iter().any(|i| {
            (key > i.lower.key.as_ref() || key == i.lower.key.as_ref() && i.lower.inclusive)
                && (key < i.upper.key.as_ref() || key == i.upper.key.as_ref() && i.upper.inclusive)
        })
    }

    #[test]
    fn interval_algebra_agrees_with_membership_and_keeps_open_gaps() {
        let mut bounds = vec![Bounds::empty(), Bounds::all()];
        for a in [1, 2, 3, 128, 129] {
            for b in [1, 2, 3, 128, 129] {
                for lower in [false, true] {
                    for upper in [false, true] {
                        bounds.push(Bounds::range(
                            Endpoint::new(vec![a], lower),
                            Endpoint::new(vec![b], upper),
                        ));
                    }
                }
            }
        }
        for a in &bounds {
            let complement = a.complement();
            for b in &bounds {
                let union = a.clone().union(b.clone());
                let intersection = a.intersect(b);
                for key in [
                    vec![1],
                    vec![2],
                    vec![2, 0],
                    vec![3],
                    vec![64],
                    vec![128],
                    vec![129],
                ] {
                    let (left, right) = (contains(a, &key), contains(b, &key));
                    assert_eq!(contains(&union, &key), left || right);
                    assert_eq!(contains(&intersection, &key), left && right);
                    assert_eq!(contains(&complement, &key), !left);
                }
            }
        }
    }
}
