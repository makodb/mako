//! Translate leading BSON intervals to secondary keys, whose suffix contains
//! the remaining compound fields and the record incarnation.
use crate::{
    error::Result,
    index_bounds::{Bounds, Endpoint},
    query::Query,
    secondary_scan::Index,
};
use bson::Bson;

pub(crate) fn leading(index: &Index, query: &Query) -> Result<Bounds> {
    let key = index.spec.get_document("key").expect("normalized index");
    let (field, direction) = key.iter().next().expect("nonempty index pattern");
    let multikey = index
        .paths
        .as_ref()
        .is_none_or(|paths| !paths[0].is_empty());
    let bounds = query
        .secondary_scan_bounds(field, multikey)?
        .unwrap_or_else(Bounds::all);
    let descending =
        crate::compare::compare(direction, &Bson::Int32(0))? == std::cmp::Ordering::Less;
    let mut result = Bounds::empty();
    for interval in bounds.intervals {
        let (mut lower, mut upper) = (interval.lower, interval.upper);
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
    Ok(result)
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
