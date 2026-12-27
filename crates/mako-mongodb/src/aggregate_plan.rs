//! Separate the source query from residual stages and prune its output using
//! every field read before an exhaustive projection or replacement.
use super::{Metadata, Stage};
use crate::{error::Result, expression::Dependencies, projection::Projection};

pub(super) struct SourcePlan {
    pub end: usize,
    pub sort: Option<usize>,
    pub projection: Option<Box<Projection>>,
    pub empty: bool,
    pub materialized: bool,
    pub metadata: Metadata,
}

impl SourcePlan {
    pub fn build(stages: &mut [Stage]) -> Result<Self> {
        let mut end = 0;
        let mut initial_match = true;
        let mut cardinality = false;
        let mut sort = None;
        for stage in stages.iter() {
            match stage {
                // Reorder combines adjacent source predicates. A second
                // match inserted by redaction belongs to the pipeline.
                Stage::Match(_) if end == 0 => (),
                Stage::Sort(_) if initial_match => {
                    sort = Some(end);
                    initial_match = false;
                }
                Stage::Skip(count) | Stage::Limit(count) => {
                    initial_match = false;
                    cardinality |= *count != 0;
                }
                _ => break,
            }
            end += 1;
        }
        for stage in &mut stages[..end] {
            if let Stage::Match(query) = stage {
                // Constructing the source query clones its expression filters,
                // even when the collection does not exist.
                if !query.trivially_false() {
                    query.validate_expression_serialization()?;
                }
                query.clear_expression_caches();
            }
        }
        let mut plan = Self {
            end,
            sort,
            projection: None,
            empty: false,
            materialized: false,
            metadata: Metadata::default(),
        };
        // Computed projections stay residual when a sort, skip or limit was
        // pushed into the source query. This also preserves cursor cache state.
        if end == stages.len() {
            return Ok(plan);
        }
        // Projection pushdown serializes the whole optimized projection before
        // checking dependencies or whether expressions can run in the source.
        let mut pushed = false;
        if let Stage::Transform(transform) = &mut stages[end] {
            if let super::Transform::Project(projection) = transform.as_mut() {
                if projection.inclusion() {
                    projection.validate_serialization(true)?;
                }
                if !cardinality && sort.is_none() && projection.pipeline_project() {
                    let mut dependencies = Dependencies::default();
                    projection.dependencies(&mut dependencies);
                    Metadata::validate(&dependencies)?;
                    pushed = dependencies.record_id || dependencies.index_key;
                }
            }
        }
        let mut dependencies = Dependencies::default();
        if let Some(index) = plan.sort {
            if let Stage::Sort(sort) = &stages[index] {
                sort.dependencies(&mut dependencies);
            }
        }
        residual_dependencies(&mut stages[end..], &mut dependencies);
        plan.metadata = Metadata::plan(stages, &dependencies, pushed, sort);
        if !dependencies.whole && dependencies.paths.is_empty() && !plan.metadata.requested() {
            plan.empty = true;
        } else if pushed
            || matches!(&stages[end], Stage::Transform(transform)
            if transform.inclusion_projection() && transform.source_projection(!cardinality && plan.sort.is_none()))
        {
            plan.materialized = matches!(&stages[end], Stage::Transform(transform)
                if !transform.source_projection(false));
            plan.end += 1;
        } else if !dependencies.whole && !plan.metadata.requested() && !dependencies.record_id {
            plan.projection = Some(Box::new(Projection::from_dependencies(dependencies)?));
        } else if matches!(&stages[end], Stage::Transform(transform)
            if transform.source_projection(false))
        {
            plan.end += 1;
        }
        Ok(plan)
    }
}

pub(super) fn plan_proximity(source: &mut crate::geo::stage::Source, stages: &mut [Stage]) {
    let mut skip = 0u64;
    let mut top = None;
    for stage in stages.iter() {
        match stage {
            Stage::Skip(count) => skip = skip.saturating_add(*count),
            Stage::Limit(count) => {
                top = skip
                    .checked_add(*count)
                    .and_then(|n| usize::try_from(n).ok());
                break;
            }
            _ => break,
        }
    }
    // Redaction stops metadata dependency discovery. Distance is always
    // needed, but the point must have been requested before this boundary.
    let point = if let Some(end) = stages
        .iter()
        .position(|stage| matches!(stage, Stage::Redact(_)))
    {
        let mut dependencies = Dependencies::default();
        for stage in &mut stages[..end] {
            residual_dependencies(std::slice::from_mut(stage), &mut dependencies);
        }
        dependencies.geo_point
    } else {
        true
    };
    source.configure(top, point);
}

pub(super) fn residual_dependencies(stages: &mut [Stage], dependencies: &mut Dependencies) {
    let mut exhaustive = false;
    // Field pruning ends at a projection. Index and sort metadata can still
    // be consumed by a later stage even after all ordinary fields change.
    let mut later = Dependencies::default();
    let mut assigned = std::collections::BTreeSet::new();
    for stage in stages {
        if exhaustive {
            stage_dependencies(stage, &mut later);
        } else {
            // Preserve paths read by the assignment itself, then ignore
            // subsequent reads of the value it produced.
            let earlier = (!assigned.is_empty()).then(|| std::mem::take(&mut dependencies.paths));
            exhaustive = stage_dependencies(stage, dependencies);
            if let Some(earlier) = earlier {
                let new = std::mem::replace(&mut dependencies.paths, earlier);
                for path in new {
                    if path.first().is_none_or(|name| !assigned.contains(name)) {
                        dependencies.insert(&path);
                    }
                }
            }
            if let Stage::Transform(t) = stage {
                if let super::Transform::Project(p) = t.as_ref() {
                    assigned.extend(p.assigned_fields().cloned());
                }
            }
            if let Stage::GraphLookup(graph) = stage {
                assigned.insert(graph.output_path()[0].clone());
            }
            if let Stage::Window(window) = stage {
                assigned.extend(window.assignments().cloned());
            }
            if let Stage::Lookup(join) = stage {
                assigned.insert(join.output_path()[0].clone());
            }
        }
        if matches!(
            stage,
            Stage::Count { .. }
                | Stage::Group(_)
                | Stage::BucketAuto(_)
                | Stage::Facet(_)
                | Stage::RankFusion(_)
        ) {
            break;
        }
    }
    dependencies.index_key |= later.index_key;
    dependencies.sort_key |= later.sort_key;
    dependencies.text_score |= later.text_score;
    dependencies.whole |= !exhaustive;
}

fn stage_dependencies(stage: &mut Stage, dependencies: &mut Dependencies) -> bool {
    match stage {
        Stage::Transform(transform) => transform.dependencies(dependencies),
        Stage::Match(query) => {
            query.dependencies(dependencies);
            false
        }
        Stage::Count { .. } => true,
        Stage::Sample(_) => {
            dependencies.random = true;
            false
        }
        Stage::GraphLookup(graph) => {
            graph.dependencies(dependencies);
            false
        }
        Stage::Redact(redact) => {
            // CURRENT can read the same path at any nesting level.
            dependencies.whole = true;
            dependencies.random |= redact.uses_random();
            false
        }
        Stage::Facet(facet) => {
            facet.dependencies(dependencies);
            true
        }
        Stage::RankFusion(fusion) => {
            fusion.branches.dependencies(dependencies);
            dependencies.whole = true;
            true
        }
        Stage::Group(group) => {
            group.dependencies(dependencies);
            true
        }
        Stage::BucketAuto(bucket) => {
            bucket.dependencies(dependencies);
            true
        }
        Stage::Densify(densify) => {
            densify.dependencies(dependencies);
            false
        }
        Stage::Window(window) => {
            window.dependencies(dependencies);
            false
        }
        Stage::Sort(sort) => {
            sort.dependencies(dependencies);
            false
        }
        Stage::Unwind(unwind) => {
            unwind.dependencies(dependencies);
            false
        }
        Stage::Lookup(join) => {
            join.dependencies(dependencies);
            false
        }
        Stage::Unpack(_)
        | Stage::MeasurementDistance(_)
        | Stage::GeoNear(_)
        | Stage::LookupCache => {
            // A prefix cache must retain fields needed by later outer
            // bindings, including branches folded away for this row.
            dependencies.whole = true;
            false
        }
        Stage::Skip(_) | Stage::Limit(_) | Stage::Union(_) => false,
    }
}
