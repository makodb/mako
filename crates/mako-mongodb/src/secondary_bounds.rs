//! Compound intervals and key checks. Shared multikey prefixes can combine
//! bounds only when their predicates refer to the same array element.
use crate::{
    error::Result,
    index_bounds::{Bounds, Endpoint},
    query::Query,
    secondary_scan::Index,
};
use bson::Bson;

#[path = "secondary_step_bounds.rs"]
mod stepping;
pub(crate) use stepping::Check;

#[derive(Clone)]
pub(crate) struct Component {
    pub name: String,
    pub logical: Bounds,
    pub descending: bool,
    physical: Bounds,
}

#[derive(Clone)]
pub(crate) struct Plan {
    pub components: Vec<Component>,
    pub scan: Bounds,
}

impl Plan {
    pub fn empty() -> Self {
        Self {
            components: Vec::new(),
            scan: Bounds::empty(),
        }
    }

    pub fn new(index: &Index, query: &Query) -> Result<Self> {
        if let Some(mut assignments) = query.secondary_assignments(index)? {
            if assignments.len() == 1 {
                return Self::from_logical(index, assignments.pop().expect("one assignment"));
            }
        }
        let key = index.spec.get_document("key").expect("normalized index");
        let names: Vec<_> = key.keys().cloned().collect();
        let mut candidates = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                query.secondary_scoped_bounds(name, index.paths.as_ref().map(|paths| &paths[i]))
            })
            .collect::<Result<Vec<_>>>()?;
        // A hint with no usable leading predicate selects a whole-index scan.
        // Trailing predicates remain FETCH filters in that fallback plan.
        if candidates
            .first()
            .is_some_and(|field| field.bounds.is_none())
        {
            for field in &mut candidates {
                *field = Default::default();
            }
        }
        for i in 1..names.len() {
            let compatible = index.paths.as_ref().is_some_and(|paths| {
                (0..i).all(|previous| {
                    paths[i].iter().all(|offset| {
                        let prefix = names[i]
                            .split('.')
                            .take(offset + 1)
                            .collect::<Vec<_>>()
                            .join(".");
                        let shared = paths[previous].iter().any(|old| {
                            names[previous]
                                .split('.')
                                .take(old + 1)
                                .collect::<Vec<_>>()
                                .join(".")
                                == prefix
                        });
                        !shared
                            || candidates[i].scope.as_ref().is_some_and(|scope| {
                                *offset < scope.length
                                    && candidates[previous].scope.as_ref() == Some(scope)
                            })
                    })
                })
            });
            if !compatible {
                candidates[i].bounds = None;
                candidates[i].scope = None;
            }
        }
        Self::from_logical(
            index,
            candidates
                .into_iter()
                .map(|field| field.bounds.unwrap_or_else(Bounds::all))
                .collect(),
        )
    }

    pub fn from_logical(index: &Index, fields: Vec<Bounds>) -> Result<Self> {
        let key = index.spec.get_document("key").expect("normalized index");
        let mut components = Vec::with_capacity(key.len());
        for ((name, direction), logical) in key.iter().zip(fields) {
            let descending =
                crate::compare::compare(direction, &Bson::Int32(0))? == std::cmp::Ordering::Less;
            components.push(Component {
                name: name.clone(),
                physical: physical(&logical, descending),
                logical,
                descending,
            });
        }
        let scan = if components
            .iter()
            .any(|field| field.logical.intervals.is_empty())
        {
            Bounds::empty()
        } else {
            prefix_ranges(&components).unwrap_or_else(|| components[0].physical.clone())
        };
        Ok(Self { components, scan })
    }

    pub fn point_variant(&self, field: usize, point: usize) -> Component {
        let mut component = self.components[field].clone();
        if component.logical.intervals.len() != 1 {
            component.logical.intervals = vec![component.logical.intervals[point].clone()];
            component.physical = physical(&component.logical, component.descending);
        }
        component
    }

    pub fn point_prefix(&self, points: Vec<Component>, scan_budget: &mut usize) -> Self {
        let mut plan = self.clone();
        for (field, point) in plan.components.iter_mut().zip(points) {
            *field = point;
        }
        plan.scan = plan.components[0].physical.clone();
        if let Some(scan) = prefix_ranges(&plan.components) {
            let bytes: usize = scan
                .intervals
                .iter()
                .map(|interval| interval.lower.key.len() + interval.upper.key.len())
                .sum();
            if bytes <= *scan_budget {
                *scan_budget -= bytes;
                plan.scan = scan;
            }
        }
        plan
    }

    pub fn sort_span(
        &self,
        key: &[u8],
        start: usize,
        count: usize,
    ) -> Result<std::ops::Range<usize>> {
        let mut offset = 0;
        let mut begin = 0;
        for (i, field) in self.components.iter().take(start + count).enumerate() {
            if i == start {
                begin = offset;
            }
            offset += crate::ordered_key::component_len(&key[offset..], field.descending)?;
        }
        Ok(begin..offset)
    }

    /// Test every component before deduplication: an earlier, nonmatching array
    /// key must not hide a later compound key belonging to the same record.
    pub fn matches(&self, key: &[u8]) -> Result<bool> {
        let end = key.len().checked_sub(12).ok_or_else(invalid)?;
        let mut offset = 0;
        for field in &self.components {
            let remaining = key.get(offset..end).ok_or_else(invalid)?;
            let length = crate::ordered_key::component_len(remaining, field.descending)?;
            let component = &remaining[..length];
            let position = field.physical.intervals.partition_point(|interval| {
                interval.upper.key.as_ref() < component
                    || interval.upper.key.as_ref() == component && !interval.upper.inclusive
            });
            let Some(interval) = field.physical.intervals.get(position) else {
                return Ok(false);
            };
            if interval.lower.key.as_ref() > component
                || interval.lower.key.as_ref() == component && !interval.lower.inclusive
            {
                return Ok(false);
            }
            offset += length;
        }
        if offset != end {
            return Err(invalid());
        }
        Ok(true)
    }
}

/// Equality prefixes let the tree seek directly to later components. Limit
/// expansion of membership products; the component checker remains exact when
/// a large product uses the leading scan instead.
fn prefix_ranges(components: &[Component]) -> Option<Bounds> {
    const MAX_INTERVALS: usize = 1024;
    const MAX_PREFIX_BYTES: usize = 8 * 1024 * 1024;
    let mut prefixes = vec![Vec::<u8>::new()];
    for field in components {
        let count = prefixes.len().checked_mul(field.logical.intervals.len())?;
        if count > MAX_INTERVALS {
            return None;
        }
        let points = field
            .logical
            .intervals
            .iter()
            .all(|interval| interval.lower == interval.upper);
        if !points {
            let mut bounds = Bounds::empty();
            let mut bytes = 0usize;
            for prefix in &prefixes {
                for interval in &field.physical.intervals {
                    bytes = bytes
                        .checked_add(prefix.len().checked_mul(2)?)?
                        .checked_add(interval.lower.key.len())?
                        .checked_add(interval.upper.key.len())?;
                    if bytes > MAX_PREFIX_BYTES {
                        return None;
                    }
                    let mut lower = prefix.clone();
                    lower.extend_from_slice(&interval.lower.key);
                    let mut upper = prefix.clone();
                    upper.extend_from_slice(&interval.upper.key);
                    bounds = bounds.union(Bounds::range(
                        Endpoint::new(lower, true),
                        Endpoint::new(upper, false),
                    ));
                }
            }
            return Some(bounds);
        }
        let mut next = Vec::with_capacity(count);
        let mut bytes = 0usize;
        for prefix in &prefixes {
            for interval in &field.logical.intervals {
                bytes = bytes
                    .checked_add(prefix.len())?
                    .checked_add(interval.lower.key.len())?;
                if bytes > MAX_PREFIX_BYTES {
                    return None;
                }
                let mut value = prefix.clone();
                value.extend(interval.lower.key.iter().map(|byte| {
                    if field.descending {
                        !byte
                    } else {
                        *byte
                    }
                }));
                next.push(value);
            }
        }
        prefixes = next;
    }
    Some(
        prefixes
            .into_iter()
            .fold(Bounds::empty(), |bounds, prefix| {
                let upper = successor(&prefix);
                bounds.union(Bounds::range(
                    Endpoint::new(prefix, true),
                    Endpoint::new(upper, false),
                ))
            }),
    )
}

fn invalid() -> crate::error::Error {
    crate::error::Error::new(1, "InternalError", "invalid compound index key")
}

fn physical(bounds: &Bounds, descending: bool) -> Bounds {
    let mut result = Bounds::empty();
    for interval in &bounds.intervals {
        let (mut lower, mut upper) = (interval.lower.clone(), interval.upper.clone());
        if descending {
            std::mem::swap(&mut lower, &mut upper);
            lower.key = lower.key.iter().map(|byte| !byte).collect();
            upper.key = upper.key.iter().map(|byte| !byte).collect();
        }
        let lower_key = if lower.inclusive {
            lower.key.to_vec()
        } else {
            successor(&lower.key)
        };
        let upper_key = if upper.inclusive {
            successor(&upper.key)
        } else {
            upper.key.to_vec()
        };
        result = result.union(Bounds::range(
            Endpoint::new(lower_key, true),
            Endpoint::new(upper_key, false),
        ));
    }
    result
}

fn successor(prefix: &[u8]) -> Vec<u8> {
    let mut next = prefix.to_vec();
    while next.last() == Some(&255) {
        next.pop();
    }
    // Every BSON component starts with a type tag other than 255, also when
    // complemented for a descending index. A finite successor always exists.
    *next.last_mut().expect("finite BSON prefix") += 1;
    next
}
