//! A count with no residual event predicate can sum the bucket cardinalities.
//! Version one stores the time column as an object. Compressed buckets put
//! the measurement count in control and need no column decompression.
use super::{grouping::Grouping, Context, Hint, Query, Result, Stage, Transform};
use bson::{doc, Bson};

pub(super) fn push_cardinality(
    stages: &mut Vec<Stage>,
    context: &Context,
    allow_disk: bool,
    hint: &Hint,
) -> Result<Option<Box<Hint>>> {
    let [Stage::Unpack(unpack), tail @ ..] = stages.as_slice() else {
        return Ok(None);
    };
    let Some(time) = unpack.unfiltered_time() else {
        return Ok(None);
    };
    let matches = tail
        .iter()
        .take_while(|s| matches!(s, Stage::Match(_)))
        .count();
    if !matches!(
        tail.get(matches),
        Some(Stage::Count { .. } | Stage::Group(_) | Stage::Limit(_))
    ) {
        return Ok(None);
    }
    let mut conditions = Vec::new();
    for stage in &tail[..matches] {
        let Stage::Match(events) = stage else {
            unreachable!()
        };
        let Some(condition) = unpack.metadata_match(events) else {
            return Ok(None);
        };
        conditions.push(condition);
    }
    let mapped = match hint {
        Hint::Index(Bson::Document(pattern)) => Some(Box::new(unpack.physical_hint(pattern))),
        _ => None,
    };
    let mut replacement = Vec::new();
    if let Some(condition) = conditions.into_iter().reduce(Query::and) {
        replacement.push(Stage::Match(condition));
    }
    let (field, projection) = match &tail[matches] {
        Stage::Count { field, .. } => (field, true),
        Stage::Group(group) => {
            let Some(field) = group.count_field() else {
                return Ok(None);
            };
            (field, false)
        }
        Stage::Limit(n) => {
            // Every surviving bucket has at least one measurement. Leave
            // the original limit after unpacking to cap the final bucket.
            replacement.push(Stage::Limit(*n));
            stages.drain(1..matches + 1);
            stages.splice(..0, replacement);
            return Ok(mapped);
        }
        _ => unreachable!(),
    };
    let count = doc! {"$cond":[{"$gte":["$control.version",2]},"$control.count",
    {"$size":{"$objectToArray":format!("$data.{time}")}}]};
    let spec = doc! {"_id":Bson::Null, field.clone():{"$sum":count}};
    let mut group = Grouping::parse(&Bson::Document(spec), context, allow_disk)?;
    group.require_classic(true);
    replacement.push(Stage::Group(Box::new(group)));
    if projection {
        let spec = doc! {field.clone():1,"_id":0};
        let project = crate::projection::Projection::parse_pipeline(&spec, false, context)?;
        replacement.push(Stage::Transform(Box::new(Transform::Project(project))));
    }
    stages.splice(..matches + 2, replacement);
    Ok(mapped)
}

/// Move metadata predicates onto bucket keys. Extrema only constrain
/// candidate buckets, so test the original measurement predicates as
/// each event is unpacked, before the next pipeline stage sees it.
pub(super) fn push_filters(stages: &mut Vec<Stage>, hint: &Hint) -> Result<Option<Box<Hint>>> {
    let [Stage::Unpack(unpack), Stage::Match(_), tail @ ..] = stages.as_slice() else {
        return Ok(None);
    };
    if !unpack.paired() || matches!(tail.first(), Some(Stage::GeoNear(_))) {
        return Ok(None);
    }
    let Stage::Match(mut events) = stages.remove(1) else {
        unreachable!()
    };
    events.optimize()?;
    if events.match_all() {
        return Ok(None);
    }
    let Stage::Unpack(unpack) = &mut stages[0] else {
        unreachable!()
    };
    let (mut buckets, events) = if let Some(meta) = &unpack.meta {
        events.split_for_transform(
            &|path| {
                if path.first()?.as_str()? != meta {
                    return None;
                }
                let mut mapped = path.to_vec();
                mapped[0] = "meta".into();
                Some(mapped)
            },
            true,
        )
    } else {
        (None, Some(events))
    };
    if let Some(mut events) = events {
        events.optimize()?;
        if let Some(candidate) = unpack.filter_events(events) {
            buckets = Some(match buckets {
                Some(meta) => meta.and(candidate),
                None => candidate,
            });
        }
    }
    let Some(buckets) = buckets else {
        return Ok(None);
    };
    let mapped = match hint {
        Hint::Index(Bson::Document(pattern)) => Some(Box::new(unpack.physical_hint(pattern))),
        _ => None,
    };
    stages.insert(0, Stage::Match(buckets));
    Ok(mapped)
}
