//! Streaming aggregation over a bounded native storage visitor. Stage state and
//! the one unreturned output survive between cursor batches.
use crate::{
    error::{Error, Result},
    expression::Context,
    expression_value::Value,
    hint::{Hint, ScanOrder},
    pipeline_stage::Transform,
    query::Query,
    storage::DocumentTransaction,
};
use bson::{Bson, Document};
use std::sync::Arc;

#[path = "aggregate_bucket.rs"]
mod bucket;
#[path = "aggregate_cardinality.rs"]
mod cardinality;
#[path = "aggregate_densify.rs"]
mod densify;
#[path = "aggregate_diagnostic.rs"]
mod diagnostic;
#[path = "aggregate_distinct.rs"]
mod distinct;
#[path = "aggregate_explain.rs"]
mod explain;
#[path = "aggregate_timeseries.rs"]
mod timeseries;
pub(crate) use explain::{FindPath, FindScan, SearchConsumer, SearchFind, SearchRead};
#[path = "aggregate_external.rs"]
mod external;
#[path = "aggregate_facet.rs"]
mod facet;
#[path = "aggregate_fill.rs"]
mod fill;
#[path = "aggregate_fusion.rs"]
mod fusion;
#[path = "aggregate_graph_lookup.rs"]
mod graph_lookup;
#[path = "aggregate_group.rs"]
mod grouping;
#[path = "aggregate_lookup.rs"]
mod lookup;
#[path = "aggregate_lookup_trial.rs"]
mod lookup_trial;
#[path = "aggregate_metadata.rs"]
mod metadata;
pub(crate) use metadata::Metadata;
#[path = "aggregate_plan.rs"]
mod plan;
#[path = "aggregate_sample.rs"]
mod sample;
#[path = "aggregate_search.rs"]
mod search;
#[path = "aggregate_secondary.rs"]
mod secondary;
#[path = "aggregate_sort.rs"]
mod sorting;
#[path = "aggregate_source.rs"]
mod source;
#[path = "aggregate_union.rs"]
mod union_with;
#[path = "aggregate_unwind.rs"]
mod unwind;
#[path = "aggregate_window.rs"]
mod window;

pub(crate) struct Pipeline {
    stages: Vec<Stage>,
    after: Option<Vec<u8>>,
    pending: Option<Value>,
    cutoff: Option<usize>,
    source_done: bool,
    source_uuid: Option<bson::Uuid>,
    source_prefix: Option<Box<Pipeline>>,
    search: Option<search::Search>,
    native_query: bool,
    native_nested: bool,
    finish: usize,
    done: bool,
    first: bool,
    query_plan: bool,
    source_end: usize,
    source_sort: Option<usize>,
    source_sort_loaded: bool,
    bounded_clustered_direction: Option<bool>,
    source_order: ScanOrder,
    source_identifier: Option<[u8; 12]>,
    source_bounds: Option<Arc<crate::index_bounds::Bounds>>,
    source_branches: Option<crate::index_branches::Cursor>,
    source_trial: Option<Box<crate::plan_trial::Executor>>,
    source_trial_work_limit: Option<usize>,
    source_trial_works: usize,
    lookup_trial_rows: Option<(source::SourceBatch, bool)>,
    lookup_scan: Option<source::LookupScan>,
    secondary: Option<secondary::Secondary>,
    distinct: Option<Box<crate::distinct::seek::Cursor>>,
    secondary_hint: bool,
    bucket_hint: Option<Box<Hint>>,
    api_strict: bool,
    secondary_sorted: bool,
    source_match_in_branches: bool,
    hinted: bool,
    natural_hint: bool,
    source_projection: Option<Box<crate::projection::Projection>>,
    source_materialized: bool,
    source_metadata: Metadata,
    source_batch: source::SourceBatch,
    source_batch_count: usize,
    lookup_input_cache: Option<source::LookupInputCache>,
    group_replay: bool,
    native_source_expressions: bool,
    // Eligibility before the point shortcut. A missing collection or
    // an explicit equality with a pushed projection may bypass it.
    native_stage_count: usize,
    classic_group_input: Option<usize>,
    // For explain, count each row arriving at the next stage. This also
    // accounts for rows returned by a blocking stage or an unwind.
    explain_rows: Option<Box<[i64]>>,
}

enum Stage {
    GeoNear(Box<crate::geo::stage::Source>),
    MeasurementDistance(Box<crate::geo::stage::Distance>),
    Transform(Box<Transform>),
    Match(Query),
    Redact(Box<crate::expression::Redact>),
    Sample(Option<Box<sorting::Sorting>>),
    Skip(u64),
    Limit(u64),
    Count { field: bson::FieldName, count: u64 },
    Unpack(Box<crate::timeseries::unpack::Unpack>),
    Unwind(Box<unwind::Unwind>),
    Sort(Box<sorting::Sorting>),
    Group(Box<grouping::Grouping>),
    BucketAuto(Box<grouping::bucket_auto::BucketAuto>),
    Densify(Box<densify::Densify>),
    Window(Box<window::Window>),
    Lookup(Box<lookup::Lookup>),
    GraphLookup(Box<graph_lookup::GraphLookup>),
    Union(Box<union_with::Union>),
    Facet(Box<facet::Facet>),
    RankFusion(Box<fusion::Fusion>),
    LookupCache,
}

impl Stage {
    fn allowed_inside_facet(&self) -> bool {
        match self {
            Self::Facet(_) | Self::RankFusion(_) | Self::GeoNear(_) => false,
            Self::Lookup(lookup) => lookup.allowed_inside_facet(),
            Self::Union(union) => union.allowed_inside_facet(),
            _ => true,
        }
    }
}

struct Batch {
    rows: Rows,
    budget: crate::cursor_batch::Budget,
    limit: usize,
}

enum Rows {
    Documents(Vec<Document>),
    Values(Vec<Value>),
}

impl Rows {
    fn new(internal: bool) -> Self {
        if internal {
            Self::Values(Vec::new())
        } else {
            Self::Documents(Vec::new())
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Documents(rows) => rows.len(),
            Self::Values(rows) => rows.len(),
        }
    }

    fn documents(self) -> Vec<Document> {
        let Self::Documents(rows) = self else {
            unreachable!("expected BSON output")
        };
        rows
    }

    fn values(self) -> Vec<Value> {
        let Self::Values(rows) = self else {
            unreachable!("expected internal output")
        };
        rows
    }
}

fn validate_expanded_length(stages: &[Stage], source_stages: usize) -> Result<()> {
    // The reference lowers count to a group and a projection even though this
    // executor implements their result with one stateful stage.
    let count: usize = stages
        .iter()
        .map(|stage| match stage {
            Stage::Count { .. } => 2,
            Stage::LookupCache => 0,
            _ => 1,
        })
        .sum();
    if count + source_stages > 1000 {
        Err(Error::new(
            5054701,
            "Location5054701",
            "Pipeline length must be no longer than 1000 stages",
        ))
    } else {
        Ok(())
    }
}

/// Move independent matches and cardinality stages before transforms. Parsing
/// has already visited every operand; expression folding happens afterward.
fn reorder(
    stages: &mut Vec<Stage>,
    correlated: &mut Vec<bool>,
    binding_names: &[bson::FieldName],
    collection_source: bool,
) {
    debug_assert_eq!(stages.len(), correlated.len());
    let mut index = 0;
    while index + 1 < stages.len() {
        if matches!((&stages[index], &stages[index + 1]),
            (Stage::Lookup(lookup), Stage::Unwind(unwind))
                if !lookup.unwinding() && lookup.output_path() == unwind.path())
        {
            let Stage::Unwind(unwind) = stages.remove(index + 1) else {
                unreachable!()
            };
            let Stage::Lookup(lookup) = &mut stages[index] else {
                unreachable!()
            };
            lookup.absorb_unwind(unwind);
            let next = correlated.remove(index + 1);
            correlated[index] |= next;
            continue;
        }
        if matches!(stages[index], Stage::Sort(_)) {
            let mut offset = 0u64;
            let mut next = index + 1;
            while next < stages.len() {
                match &stages[next] {
                    Stage::Skip(count) => {
                        let Some(sum) = offset
                            .checked_add(*count)
                            .filter(|sum| *sum <= i64::MAX as u64)
                        else {
                            break;
                        };
                        offset = sum;
                    }
                    Stage::Limit(count) => {
                        let Some(limit) = offset
                            .checked_add(*count)
                            .filter(|sum| *sum <= i64::MAX as u64)
                        else {
                            break;
                        };
                        let Stage::Sort(sort) = &mut stages[index] else {
                            unreachable!()
                        };
                        sort.top = Some(sort.top.map_or(limit, |old| old.min(limit)));
                        stages.remove(next);
                        correlated.remove(next);
                        continue;
                    }
                    Stage::Transform(_) => (),
                    _ => break,
                }
                next += 1;
            }
            if index + 1 == stages.len() {
                break;
            }
            if let (Stage::Sort(previous), Stage::Sort(next)) = (&stages[index], &stages[index + 1])
            {
                if previous.top.is_none() || previous.same_pattern(next) {
                    let top = previous.top;
                    stages.remove(index);
                    correlated.remove(index);
                    if let (Some(top), Stage::Sort(next)) = (top, &mut stages[index]) {
                        next.top = Some(next.top.map_or(top, |old| old.min(top)));
                    }
                    index = index.saturating_sub(1);
                    continue;
                }
            }
        }
        // Densification can drain several partitions at the end. A window
        // can overwrite a sort key. Otherwise retain a compatible ordering.
        if index > 0 {
            if let [Stage::Sort(input), stage, Stage::Sort(output)] = &stages[index - 1..=index + 1]
            {
                let preserves = match stage {
                    Stage::Densify(stage) => stage.preserves_order(),
                    Stage::Window(window) => window.preserves(output),
                    _ => false,
                };
                if preserves && input.provides_order(output) {
                    if let Some(limit) = output.top {
                        stages[index + 1] = Stage::Limit(limit);
                    } else {
                        stages.remove(index + 1);
                        correlated.remove(index + 1);
                    }
                    continue;
                }
            }
        }
        if let (Stage::Lookup(lookup), Stage::Sort(sort)) = (&stages[index], &stages[index + 1]) {
            if !lookup.unwinding() && sort.paths().all(|path| lookup.preserves_path(path)) {
                stages.swap(index, index + 1);
                correlated.swap(index, index + 1);
                index = index.saturating_sub(1);
                continue;
            }
        }
        // A non-expanding join preserves cardinality. The cursor can
        // consume skips and limits before reading any foreign collection.
        if collection_source
            && matches!(&stages[index],Stage::Lookup(l) if !l.unwinding())
            && matches!(&stages[index + 1], Stage::Skip(_) | Stage::Limit(_))
            && stages[..index].iter().all(|s| {
                matches!(
                    s,
                    Stage::Match(_)
                        | Stage::Skip(_)
                        | Stage::Limit(_)
                        | Stage::Transform(_)
                        | Stage::Sort(_)
                ) || matches!(s,Stage::Lookup(l) if !l.unwinding())
            })
        {
            stages.swap(index, index + 1);
            correlated.swap(index, index + 1);
            index = index.saturating_sub(1);
            continue;
        }
        if let (Stage::Unwind(unwind), Stage::Sort(sort)) = (&stages[index], &stages[index + 1]) {
            if (sort.top.is_none() || unwind.preserves())
                && sort.paths().all(|path| unwind.input_path(path).is_some())
            {
                let top = sort.top;
                stages.swap(index, index + 1);
                correlated.swap(index, index + 1);
                if let Some(top) = top {
                    stages.insert(index + 2, Stage::Limit(top));
                    correlated.insert(index + 2, false);
                }
                index = index.saturating_sub(1);
                continue;
            }
        }
        if let (Stage::Skip(previous), Stage::Skip(next)) = (&stages[index], &stages[index + 1]) {
            // Keep two skips if a combined count would not fit in BSON.
            if let Some(sum) = previous
                .checked_add(*next)
                .filter(|n| *n <= i64::MAX as u64)
            {
                stages[index] = Stage::Skip(sum);
                stages.remove(index + 1);
                let next = correlated.remove(index + 1);
                correlated[index] |= next;
                continue;
            }
        }
        if let (Stage::Limit(previous), Stage::Limit(next)) = (&stages[index], &stages[index + 1]) {
            stages[index] = Stage::Limit((*previous).min(*next));
            stages.remove(index + 1);
            correlated.remove(index + 1);
            continue;
        }
        if let Stage::Limit(count) = stages[index + 1] {
            // An unwind of the traversal output is part of the join.
            // A second limit between these stages would split that join.
            let on_graph = index > 0
                && matches!(
                    (&stages[index - 1], &stages[index]),
                    (Stage::GraphLookup(graph), Stage::Unwind(u)) if u.path() == graph.output_path()
                );
            let push = match &mut stages[index] {
                Stage::Unwind(unwind) if !on_graph => unwind.push_limit(count),
                _ => false,
            };
            if push {
                stages.insert(index, Stage::Limit(count));
                correlated.insert(index, false);
                index = index.saturating_sub(1);
                continue;
            }
        }
        // Skip and sample can commute with a one-to-one transform. A limit crosses
        // projections when extracted into the initial query, and otherwise
        // stays after them (for example, after an unwind).
        if matches!(&stages[index], Stage::Transform(_))
            && (matches!(&stages[index + 1], Stage::Skip(_) | Stage::Sample(_))
                || (collection_source
                    && matches!(&stages[index + 1], Stage::Limit(_))
                    && stages[..index].iter().enumerate().all(|(i, s)| {
                        (i == 0 && matches!(s, Stage::Match(_)))
                            || matches!(
                                s,
                                Stage::Transform(_)
                                    | Stage::Skip(_)
                                    | Stage::Limit(_)
                                    | Stage::Sort(_)
                            )
                    })))
        {
            stages.swap(index, index + 1);
            correlated.swap(index, index + 1);
            index = index.saturating_sub(1);
            continue;
        }
        if matches!(&stages[index], Stage::Match(_))
            && matches!(&stages[index + 1], Stage::Match(_))
        {
            let Stage::Match(next) = stages.remove(index + 1) else {
                unreachable!()
            };
            let Stage::Match(previous) = stages.remove(index) else {
                unreachable!()
            };
            let query = if collection_source && index == 0 {
                previous.and(next)
            } else {
                previous.combine_stages(next)
            };
            stages.insert(index, Stage::Match(query));
            let next = correlated.remove(index + 1);
            correlated[index] |= next;
            index = index.saturating_sub(1);
            continue;
        }
        if (matches!(&stages[index], Stage::Transform(transform) if transform.permits_match_movement())
            || matches!(&stages[index], Stage::Sort(sort) if sort.top.is_none())
            || matches!(
                &stages[index],
                Stage::Count { .. } | Stage::Unwind(_) | Stage::Lookup(_)
            ))
            && matches!(&stages[index + 1], Stage::Match(_))
        {
            let Stage::Match(query) = stages.remove(index + 1) else {
                unreachable!()
            };
            let query_correlated = correlated.remove(index + 1);
            let renames =
                matches!(&stages[index], Stage::Transform(transform) if transform.renames_fields());
            let (before, after) = query.split_for_transform(
                &|path| match &stages[index] {
                    Stage::Transform(transform) => transform.input_path(path),
                    Stage::Unwind(unwind) => unwind.input_path(path),
                    Stage::Lookup(lookup) => lookup.preserves_path(path).then(|| path.to_vec()),
                    Stage::Sort(_) => Some(path.to_vec()),
                    // Count replaces every input field; only clauses with no field
                    // dependencies can cross its grouping operation.
                    Stage::Count { .. } => None,
                    _ => unreachable!(),
                },
                renames,
            );
            let mut absorbed = false;
            if let Some(mut after) = after {
                let reads_binding =
                    query_correlated && after.needs_lookup_reexecution(binding_names);
                absorbed = match &mut stages[index] {
                    Stage::Lookup(lookup) => lookup.absorb_match(&after),
                    _ => false,
                };
                if absorbed {
                    correlated[index] |= reads_binding;
                } else {
                    stages.insert(index + 1, Stage::Match(after));
                    correlated.insert(index + 1, reads_binding);
                }
            }
            if let Some(mut before) = before {
                let reads_binding =
                    query_correlated && before.needs_lookup_reexecution(binding_names);
                stages.insert(index, Stage::Match(before));
                correlated.insert(index, reads_binding);
                index = index.saturating_sub(1);
                continue;
            }
            if absorbed {
                continue;
            }
        }
        index += 1;
    }
    // Install one safe prefilter at the end of each optimization pass.
    // The next pass may move or merge it into a source query. Leaving
    // the original predicate after $redact is essential for correctness.
    for index in (0..stages.len().saturating_sub(1)).rev() {
        if let (Stage::Redact(_), Stage::Match(query)) = (&stages[index], &stages[index + 1]) {
            if let Some(before) = query.before_redaction() {
                stages.insert(index, Stage::Match(before));
                correlated.insert(index, false);
            }
        }
    }
}

impl Batch {
    fn full(&self) -> bool {
        self.rows.len() == self.limit
    }
}

impl Pipeline {
    pub fn set_api_strict(&mut self, strict: bool) {
        self.api_strict = strict;
        if let Some(prefix) = &mut self.source_prefix {
            prefix.set_api_strict(strict);
        }
        if let Some(trial) = &mut self.source_trial {
            trial.set_api_strict(strict);
        }
    }

    pub fn parse(
        values: &[Bson],
        context: &Context,
        allow_disk: bool,
        hint: &Hint,
    ) -> Result<Self> {
        Self::parse_mode(values, context, allow_disk, hint, true, None)
    }

    pub(crate) fn validate_view(values: &[Bson], context: &Context) -> Result<()> {
        Self::parse_source_stages(values, context, true).map(|_| ())
    }

    pub fn parse_external(values: &[Bson], context: &Context, allow_disk: bool) -> Result<Self> {
        Self::parse_mode(values, context, allow_disk, &Hint::None, false, None)
    }

    // A leading match on a collection (including an expanded view) becomes
    // a query. The text index planner validates its alternative branches.
    fn parse_source_stages(
        values: &[Bson],
        context: &Context,
        allow_disk: bool,
    ) -> Result<Vec<Stage>> {
        Self::parse_stages_observed(values, context, allow_disk, true, false, |_| {})
    }

    fn parse_stages(
        values: &[Bson],
        context: &Context,
        allow_disk: bool,
        collection_source: bool,
    ) -> Result<Vec<Stage>> {
        let stages = Self::parse_stages_observed(
            values,
            context,
            allow_disk,
            collection_source,
            false,
            |_| {},
        )?;
        // A stand-alone match cannot execute an index union.
        if matches!(stages.first(), Some(Stage::Match(query)) if query.text_under_or()) {
            return Err(Error::bad_value(
                "$text cannot appear inside $or in an aggregation $match",
            )
            .before_execution());
        }
        Ok(stages)
    }

    fn parse_stages_observed(
        values: &[Bson],
        context: &Context,
        allow_disk: bool,
        collection_source: bool,
        documents_source: bool,
        mut after_stage: impl FnMut(usize),
    ) -> Result<Vec<Stage>> {
        crate::pipeline_stage::validate_envelope(values)?;
        let source_stages = usize::from(!collection_source);
        if values.len() + usize::from(!collection_source && !documents_source) > 1000 {
            return Err(Error::new(
                7749501,
                "Location7749501",
                "Pipeline length must be no longer than 1000 stages.",
            ));
        }
        let geo_context = std::cell::OnceCell::new();
        let fusion_context = std::cell::OnceCell::new();
        let text_context = std::cell::OnceCell::new();
        let mut stages = Vec::new();
        let mut context = context;
        let mut parsed_classic = context.is_lookup_pipeline();
        // Correlated lookup records one dependency bit per parsed stage.
        // Keep that order intact until its cache boundary has been placed.
        let mut union_budget = if context.is_lookup_pipeline() {
            0
        } else {
            crate::MAX_BSON_BYTES
        };
        let mut documents = Vec::new();
        let mut split_event = false;
        for (index, value) in values.iter().enumerate() {
            let (name, operand) = value.as_document().unwrap().iter().next().unwrap();
            if crate::deployment_stage::parse(
                name.as_str().unwrap(),
                operand,
                context.api_strict(),
            )? {
                split_event = true;
                continue;
            }
            if let Some(
                key @ (crate::query_source::SETTINGS
                | crate::query_source::STATS
                | crate::query_source::SAMPLED),
            ) = name.as_str()
            {
                crate::query_source::nested(key, operand, context, collection_source)?;
            }
            if name == "$documents" {
                // The server expands $documents into a projection. This
                // matters for bare projection flags and nested objects.
                let projection = crate::projection::Projection::parse_pipeline(
                    &bson::doc! {"_tempDocumentsField":operand},
                    false,
                    context,
                )
                .map_err(|error| error.with_context("Invalid $documents"))?;
                stages.push(Stage::Transform(Box::new(Transform::DocumentsArray(
                    projection,
                ))));
                after_stage(index);
                stages.push(Stage::Unwind(Box::new(unwind::Unwind::parse(
                    &Bson::String("$_tempDocumentsField".into()),
                )?)));
                after_stage(index);
                stages.push(Stage::Transform(Box::new(Transform::DocumentsRoot)));
                after_stage(index);
                parsed_classic = true;
                documents.push(index);
                continue;
            }
            if name == "$densify" {
                for stage in densify::parse(operand, allow_disk)? {
                    stages.push(stage);
                    after_stage(index);
                }
                parsed_classic = true;
                continue;
            }
            if name == "$fill" || name == "$setWindowFields" {
                let expanded = if name == "$fill" {
                    fill::expand(operand, context, allow_disk)?
                } else {
                    window::parse(operand, context, allow_disk)?
                };
                for stage in expanded {
                    stages.push(stage);
                    after_stage(index);
                }
                parsed_classic = true;
                continue;
            }
            if let Some(transform) = Transform::parse(name, operand, context)? {
                parsed_classic |= transform.parsed_classic_group();
                union_with::append(
                    &mut stages,
                    Stage::Transform(Box::new(transform)),
                    value,
                    &mut union_budget,
                )?;
                after_stage(index);
                continue;
            }
            let stage = match name.as_str() {
                Some("$rankFusion") => {
                    if !collection_source || index != 0 {
                        return Err(Error::bad_value(
                            "$rankFusion requires a collection and must come first",
                        ));
                    }
                    let stage = fusion::Fusion::parse(operand, context, allow_disk)?;
                    context =
                        fusion_context.get_or_init(|| context.clone().with_fusion(stage.details));
                    parsed_classic = true;
                    Stage::RankFusion(Box::new(stage))
                }
                Some("$geoNear") => {
                    let source = crate::geo::stage::Source::parse(operand, context, allow_disk)?;
                    if !collection_source {
                        return Err(Error::new(
                            73,
                            "InvalidNamespace",
                            "{aggregate: 1} is not valid for '$geoNear'; a collection is required.",
                        ));
                    }
                    let metadata = match stages.as_slice() {
                        [Stage::Unpack(unpack), ..] => {
                            source.metadata_path(unpack.meta.as_deref()).is_some()
                        }
                        _ => true,
                    };
                    context = geo_context.get_or_init(|| context.clone().with_proximity(metadata));
                    parsed_classic = true;
                    Stage::GeoNear(Box::new(source))
                }
                Some("$sample") => {
                    parsed_classic = true;
                    Stage::Sample(sample::parse_stage(operand, allow_disk)?)
                }
                Some("$redact") => {
                    parsed_classic = true;
                    Stage::Redact(Box::new(crate::expression::Redact::parse(
                        operand, context,
                    )?))
                }
                Some("$unionWith") => {
                    parsed_classic = true;
                    Stage::Union(Box::new(union_with::Union::parse(
                        operand, context, allow_disk,
                    )?))
                }
                Some("$graphLookup") => {
                    parsed_classic = true;
                    Stage::GraphLookup(Box::new(graph_lookup::GraphLookup::parse(
                        operand, context, allow_disk,
                    )?))
                }
                Some("$lookup") => Stage::Lookup(Box::new(lookup::Lookup::parse(
                    operand, context, allow_disk,
                )?)),
                Some("$facet") => {
                    parsed_classic = true;
                    Stage::Facet(Box::new(facet::Facet::parse(
                        operand,
                        context,
                        allow_disk,
                        collection_source,
                    )?))
                }
                Some(crate::storage::list_catalog::NAME) => {
                    crate::storage::list_catalog::validate(
                        operand,
                        context.database(),
                        collection_source,
                        context.api_strict(),
                    )?;
                    return Err(crate::storage::list_catalog::placement());
                }
                Some(crate::storage::catalog_stage::NAME) => {
                    crate::storage::catalog_stage::Request::parse(
                        operand,
                        collection_source,
                        context.api_strict(),
                    )?;
                    return Err(crate::storage::catalog_stage::Request::placement());
                }
                Some("$group") => {
                    let mut group = grouping::Grouping::parse(operand, context, allow_disk)?;
                    group.require_classic(parsed_classic);
                    Stage::Group(Box::new(group))
                }
                Some("$sortByCount") => {
                    let mut group =
                        grouping::Grouping::parse_sort_by_count(operand, context, allow_disk)?;
                    group.require_classic(parsed_classic);
                    stages.push(Stage::Group(Box::new(group)));
                    // Keep lookup binding flags aligned with expanded stages.
                    // The generated sort observes no additional local variables.
                    after_stage(index);
                    Stage::Sort(Box::new(sorting::Sorting::parse(
                        &Bson::Document(bson::doc! {"count": -1}),
                        allow_disk,
                    )?))
                }
                Some("$bucketAuto") => {
                    parsed_classic = true;
                    Stage::BucketAuto(Box::new(grouping::bucket_auto::BucketAuto::parse(
                        operand, context, allow_disk,
                    )?))
                }
                Some("$bucket") => {
                    let mut group = bucket::parse(operand, context, allow_disk)?;
                    group.require_classic(parsed_classic);
                    stages.push(Stage::Group(Box::new(group)));
                    after_stage(index);
                    Stage::Sort(Box::new(sorting::Sorting::parse(
                        &Bson::Document(bson::doc! {"_id": 1}),
                        allow_disk,
                    )?))
                }
                Some("$sort") => Stage::Sort(Box::new(sorting::Sorting::parse_stage(
                    operand,
                    allow_disk,
                    Some(context),
                )?)),
                Some("$_internalUnpackBucket") => {
                    let unpack = crate::timeseries::unpack::Unpack::parse(operand, context)?;
                    if stages.iter().any(|s| matches!(s, Stage::Unpack(_))) {
                        return Err(Error::new(
                            7183900,
                            "Location7183900",
                            "$_internalUnpackBucket can only be used once in the pipeline",
                        ));
                    }
                    parsed_classic = true;
                    Stage::Unpack(Box::new(unpack))
                }
                Some("$unwind") => Stage::Unwind(Box::new(unwind::Unwind::parse(operand)?)),
                Some("$match") => {
                    let document = operand.as_document().ok_or_else(|| {
                        Error::new(
                            15959,
                            "Location15959",
                            "the match filter must be an expression in an object",
                        )
                    })?;
                    let document = sample::match_filter(document)?;
                    let query = if context.text_score() {
                        Query::parse_unoptimized(
                            &document,
                            &context.clone().with_text_score(false),
                        )?
                    } else {
                        Query::parse_unoptimized(&document, context)?
                    };
                    if query.text().is_some() {
                        if index != 0 {
                            return Err(Error::new(
                                17313,
                                "Location17313",
                                "$match with $text is only allowed as the first pipeline stage",
                            )
                            .before_execution());
                        }
                        if !collection_source {
                            return Err(Error::new(
                                40218,
                                "Location40218",
                                "query requires text score metadata, but it is not available",
                            ));
                        }
                        context =
                            text_context.get_or_init(|| context.clone().with_text_score(true));
                    }
                    if query.near().is_some() {
                        return Err(crate::geo::near::prohibited());
                    }
                    Stage::Match(query)
                }
                Some("$skip") | Some("$limit") => {
                    let count = cardinality::parse(name.as_str().unwrap(), operand)?;
                    if name == "$skip" {
                        Stage::Skip(count)
                    } else {
                        Stage::Limit(count)
                    }
                }
                Some("$count") => {
                    let field = operand.as_string_bytes().ok_or_else(|| {
                        Error::new(
                            40156,
                            "Location40156",
                            "the count field must be a non-empty string",
                        )
                    })?;
                    if field.is_empty() {
                        return Err(Error::new(
                            40157,
                            "Location40157",
                            "the count field must be a non-empty string",
                        ));
                    }
                    if field.starts_with(b"$") {
                        return Err(Error::new(
                            40158,
                            "Location40158",
                            "the count field cannot be a $-prefixed path",
                        ));
                    }
                    if field.contains(&0) {
                        return Err(Error::new(
                            40159,
                            "Location40159",
                            "the count field cannot contain a null byte",
                        ));
                    }
                    if field.contains(&b'.') {
                        return Err(Error::new(
                            40160,
                            "Location40160",
                            "the count field cannot contain '.'",
                        ));
                    }
                    if field == b"_id" {
                        return Err(Error::new(
                            15948,
                            "Location15948",
                            "a group's _id may only be specified once",
                        ));
                    }
                    Stage::Count {
                        field: field.into(),
                        count: 0,
                    }
                }
                _ => {
                    return Err(Error::unsupported(format!(
                        "aggregation stage {name} is not implemented"
                    )))
                }
            };
            union_with::append(&mut stages, stage, value, &mut union_budget)?;
            after_stage(index);
        }
        let document_queues = documents
            .len()
            .saturating_sub(usize::from(documents_source));
        validate_expanded_length(&stages, source_stages + document_queues)?;
        if !documents.is_empty() {
            if collection_source && documents[0] == 0 {
                return Err(Error::new(
                    73,
                    "InvalidNamespace",
                    "'$documents' can only be run with {aggregate: 1}",
                ));
            }
            if documents_source && documents[0] != 0 {
                let first = values[0].as_document().unwrap().keys().next().unwrap();
                return Err(Error::new(
                    73,
                    "InvalidNamespace",
                    format!(
                        "{{aggregate: 1}} is not valid for '{first}'; a collection is required."
                    ),
                ));
            }
            if !documents_source || documents.len() > 1 {
                return Err(Error::new(
                    40602,
                    "Location40602",
                    "$documents is only valid as the first stage in a pipeline",
                ));
            }
        }
        if split_event {
            return Err(crate::deployment_stage::split_error(
                values,
                !collection_source && !documents_source,
            ));
        }
        Ok(stages)
    }

    pub fn parse_document_source(
        values: &[Bson],
        context: &Context,
        allow_disk: bool,
    ) -> Result<Self> {
        let stages = Self::parse_stages_observed(values, context, allow_disk, false, true, |_| {})?;
        Self::from_stages(stages, &Hint::None, false, 1)
    }

    fn parse_mode(
        values: &[Bson],
        context: &Context,
        allow_disk: bool,
        hint: &Hint,
        collection_source: bool,
        filter: Option<Query>,
    ) -> Result<Self> {
        let source_stages = usize::from(!collection_source);
        let mut stages = if collection_source {
            Self::parse_source_stages(values, context, allow_disk)?
        } else {
            Self::parse_stages(values, context, allow_disk, false)?
        };
        let bucket_hint = timeseries::push_cardinality(&mut stages, context, allow_disk, hint)?;
        let bucket_hint = timeseries::push_filters(&mut stages, hint)?.or(bucket_hint);
        let mut pipeline = Self::from_stages_cached(
            stages,
            bucket_hint.as_deref().unwrap_or(hint),
            collection_source,
            source_stages,
            None,
            &[],
            filter,
        )?;
        pipeline.bucket_hint = bucket_hint;
        Ok(pipeline)
    }

    fn parse_documents(
        values: &[Bson],
        context: &Context,
        allow_disk: bool,
        filter: Option<Query>,
    ) -> Result<Self> {
        Self::parse_documents_cached(values, context, allow_disk, None, &[], filter)
    }

    fn parse_documents_cached(
        values: &[Bson],
        context: &Context,
        allow_disk: bool,
        cache: Option<(Vec<bool>, source::LookupInputCache)>,
        binding_names: &[bson::FieldName],
        filter: Option<Query>,
    ) -> Result<Self> {
        let mut stages = Self::parse_stages(values, context, allow_disk, false)?;
        stages.insert(0, Stage::Transform(Box::new(Transform::DocumentsRoot)));
        let cache = cache.map(|(mut correlated, cache)| {
            correlated.insert(0, false);
            (correlated, cache)
        });
        // $documents expands to a source queue, array projection, unwind and
        // root replacement. The first three are supplied by the producer.
        Self::from_stages_cached(stages, &Hint::None, false, 3, cache, binding_names, filter)
    }

    fn parse_lookup(
        values: &[Bson],
        context: &Context,
        allow_disk: bool,
        correlated: Vec<bool>,
        cache: source::LookupInputCache,
        binding_names: &[bson::FieldName],
        filter: Option<Query>,
    ) -> Result<Self> {
        let stages = Self::parse_source_stages(values, context, allow_disk)?;
        Self::from_stages_cached(
            stages,
            &Hint::None,
            true,
            0,
            Some((correlated, cache)),
            binding_names,
            filter,
        )
    }

    fn from_stages(
        stages: Vec<Stage>,
        hint: &Hint,
        collection_source: bool,
        source_stages: usize,
    ) -> Result<Self> {
        Self::from_stages_cached(
            stages,
            hint,
            collection_source,
            source_stages,
            None,
            &[],
            None,
        )
    }

    fn from_stages_cached(
        mut stages: Vec<Stage>,
        hint: &Hint,
        collection_source: bool,
        source_stages: usize,
        mut cache: Option<(Vec<bool>, source::LookupInputCache)>,
        binding_names: &[bson::FieldName],
        filter: Option<Query>,
    ) -> Result<Self> {
        if let Some(filter) = filter {
            // Retain matcher nodes through foreign optimization. Planner BSON
            // serialization can erase field dependencies, as with an empty $in.
            stages.push(Stage::Match(filter));
            if let Some((correlated, _)) = &mut cache {
                correlated.push(false);
            }
        }
        validate_expanded_length(&stages, source_stages)?;
        // An empty metadata match can move ahead of the unpack. A zero
        // skip, and matches without a metadata path, block the rewrite.
        if let [Stage::Unpack(unpack), middle, Stage::GeoNear(_), ..] = stages.as_slice() {
            if matches!(middle, Stage::Skip(0))
                || matches!(middle,Stage::Match(_) if unpack.meta.is_none())
            {
                return Err(crate::geo::stage::placement());
            }
        }
        let mut lookup_input_cache = None;
        if let Some((mut correlated, mut cache)) = cache {
            // Place the cache after stage movement but before expression
            // folding removes references, empty matches or zero skips.
            reorder(
                &mut stages,
                &mut correlated,
                binding_names,
                collection_source,
            );
            cache.start();
            let split = correlated
                .iter()
                .position(|value| *value)
                .unwrap_or(stages.len());
            if split == 0 || cache.abandoned() {
                cache.abandon_build();
            } else {
                stages.insert(split, Stage::LookupCache);
                if cache.ready() {
                    stages.drain(..split);
                }
            }
            lookup_input_cache = Some(cache);
        } else {
            stages.retain(|stage| !matches!(stage, Stage::Skip(0)));
            let mut correlated = vec![false; stages.len()];
            reorder(&mut stages, &mut correlated, &[], collection_source);
        }
        stages.retain(|stage| !matches!(stage, Stage::Skip(0)));
        let mut elided_query_classic = false;
        let optimization_error = |error: Error| error.with_context("Failed to optimize pipeline");
        for stage in &mut stages {
            match stage {
                Stage::Transform(transform) => transform.optimize().map_err(optimization_error)?,
                Stage::Group(group) => group.optimize().map_err(optimization_error)?,
                Stage::BucketAuto(bucket) => bucket.optimize().map_err(optimization_error)?,
                Stage::Window(window) => window.optimize().map_err(optimization_error)?,
                Stage::Facet(facet) => facet.optimize().map_err(optimization_error)?,
                Stage::RankFusion(fusion) => {
                    fusion.branches.optimize().map_err(optimization_error)?
                }
                Stage::Union(union) => union.optimize().map_err(optimization_error)?,
                Stage::Redact(redact) => redact.optimize().map_err(optimization_error)?,
                Stage::Match(query) => {
                    query.optimize().map_err(optimization_error)?;
                    elided_query_classic |= query.match_all() && query.parsed_classic_group();
                }
                _ => (),
            }
        }
        stages.retain(|stage| !matches!(stage, Stage::Match(query) if query.match_all()));
        // A metadata-only filter can move ahead of a measurement distance
        // calculation. A metadata proximity cursor itself must stay first.
        if let [Stage::Unpack(unpack), rest @ ..] = stages.as_mut_slice() {
            let meta = unpack.meta.as_deref();
            let offset = rest
                .iter()
                .take_while(
                    |s| matches!(s, Stage::Match(query) if unpack.metadata_match(query).is_some()),
                )
                .count();
            if let Some(Stage::GeoNear(source)) = rest.get_mut(offset) {
                if offset != 0 && source.metadata_path(meta).is_some() {
                    return Err(crate::geo::stage::placement());
                }
                let distance = source.for_series(meta).map_err(|e| match e.code {
                    5860402 | 7555701 | 7555702 => crate::geo::stage::placement(),
                    _ => optimization_error(e),
                })?;
                if let Some(distance) = distance {
                    let sort = sorting::Sorting::parse(&distance.order(), source.allow_disk())?;
                    rest[offset] = Stage::MeasurementDistance(Box::new(distance));
                    stages.insert(offset + 2, Stage::Sort(Box::new(sort)));
                } else {
                    stages.swap(0, 1);
                }
            }
        }
        let mut correlated = vec![false; stages.len()];
        reorder(&mut stages, &mut correlated, &[], collection_source);
        for stage in &mut stages {
            if let Stage::Match(query) = stage {
                query.optimize().map_err(optimization_error)?;
                elided_query_classic |= query.match_all() && query.parsed_classic_group();
            }
        }
        stages.retain(|stage| !matches!(stage, Stage::Match(query) if query.match_all()));
        validate_expanded_length(&stages, source_stages)?;
        if let Some(at) = stages.iter().position(|s| matches!(s, Stage::Unpack(_))) {
            let (prefix, tail) = stages.split_at_mut(at + 1);
            let Stage::Unpack(unpack) = &mut prefix[at] else {
                unreachable!()
            };
            let mut deps = crate::expression::Dependencies::default();
            plan::residual_dependencies(tail, &mut deps);
            unpack.project(deps);
        }
        let search = if matches!(stages.first(), Some(Stage::GeoNear(_))) {
            let Stage::GeoNear(mut source) = stages.remove(0) else {
                unreachable!()
            };
            plan::plan_proximity(&mut source, &mut stages);
            Some(search::Search::Proximity(source))
        } else if matches!(stages.first(),Some(Stage::Match(query)) if query.text().is_some()) {
            let Stage::Match(query) = stages.remove(0) else {
                unreachable!()
            };
            Some(search::Search::text(query, &stages))
        } else {
            None
        };
        if stages
            .iter()
            .any(|stage| matches!(stage, Stage::GeoNear(_)))
        {
            return Err(crate::geo::stage::placement());
        }
        let collection_source = collection_source && search.is_none();
        for stage in &stages {
            match stage {
                Stage::Sort(sort) => sort.validate()?,
                Stage::Group(group) => group.validate_patterns()?,
                _ => (),
            }
        }
        // In 8.0 a prefix of query stages and inclusion projections can feed
        // the newer group executor. Replacement, exclusion and unwind stages
        // retain classic accumulator semantics for all following groups.
        // Match expression parsing affects the source query even when an
        // optimizer removes the filter. Projection flags affect later groups.
        // Sampling requires the classic executor even when it appears
        // after a group or in just one of the facet's input consumers.
        let sample = stages.iter().any(|stage| match stage {
            Stage::Sample(_) => true,
            Stage::Facet(facet) => facet.contains_sample(),
            Stage::RankFusion(fusion) => fusion.branches.contains_sample(),
            _ => false,
        });
        let mut classic = !collection_source || elided_query_classic || sample;
        let mut group_replay = false;
        let mut native_count = false;
        let mut transformed = false;
        let mut source_restriction = false;
        let mut grouped = false;
        for stage in &mut stages {
            // Adjacent groups can remain in the newer executor. A residual
            // pipeline stage between them ends that executable prefix. A basic
            // lookup can also consume a group's values without BSON cloning.
            if grouped && !matches!(stage, Stage::Group(_) | Stage::Lookup(_)) {
                classic = true;
            }
            match stage {
                Stage::Match(query) => classic |= transformed || query.parsed_classic_group(),
                Stage::Group(group) => {
                    classic |= group.requires_classic();
                    group.set_classic(classic);
                    group_replay |= !classic;
                    transformed = true;
                    grouped = true;
                }
                Stage::Transform(transform) => {
                    classic |= !transform.inclusion_projection()
                        || (source_restriction && !transform.source_projection(false));
                    transformed = true;
                }
                Stage::Sort(_) => {
                    classic |= transformed;
                    source_restriction = true;
                }
                Stage::Skip(_) | Stage::Limit(_) => source_restriction = true,
                Stage::Lookup(lookup) => {
                    lookup.set_classic_keys(classic);
                    classic = true;
                }
                Stage::Count { .. } => {
                    // $count lowers to a native group when its input prefix
                    // supports that executor, including its source filters.
                    native_count |= !classic;
                    classic = true;
                }
                Stage::Unpack(_)
                | Stage::MeasurementDistance(_)
                | Stage::Unwind(_)
                | Stage::GeoNear(_)
                | Stage::GraphLookup(_)
                | Stage::LookupCache
                | Stage::Facet(_)
                | Stage::RankFusion(_)
                | Stage::Union(_)
                | Stage::Sample(_)
                | Stage::BucketAuto(_)
                | Stage::Densify(_)
                | Stage::Window(_)
                | Stage::Redact(_) => classic = true,
            }
        }
        let mut source_order = hint.order()?;
        let natural_hint = hint.natural_direction()?.is_some();
        let source_plan = if collection_source {
            plan::SourcePlan::build(&mut stages)?
        } else {
            plan::SourcePlan {
                end: 0,
                sort: None,
                projection: None,
                empty: false,
                materialized: false,
                metadata: Metadata::default(),
            }
        };
        let source_end = source_plan.end;
        if source_plan.materialized {
            if let Some(Stage::Transform(transform)) = stages.get_mut(source_end - 1) {
                if let Transform::Project(projection) = transform.as_mut() {
                    projection.reparse_constants();
                }
            }
        }
        let mut native_stage_count = 0;
        for stage in &stages[source_end..] {
            match stage {
                Stage::Group(group) if !group.classic => native_stage_count += 1,
                // The final projection ends the prefix. The count's
                // internal group can still consume a preceding group.
                Stage::Count { .. } if native_count || native_stage_count != 0 => {
                    native_stage_count += 1;
                    break;
                }
                _ => break,
            }
        }
        let point_group = collection_source && !hint.explicit()
            && source_plan.sort.is_none_or(|index| matches!(&stages[index], Stage::Sort(sort) if sort.identifier_direction().is_some()))
            && matches!(stages.first(), Some(Stage::Match(query)) if query.fast_point_id().is_some()
                && (query.literal_id || !stages.iter().any(|stage| matches!(stage, Stage::Transform(_)))));
        if point_group {
            let mut after_group = false;
            for stage in &mut stages {
                match stage {
                    Stage::Group(group) => {
                        group.set_classic(true);
                        after_group = true;
                    }
                    Stage::Lookup(lookup) if after_group => lookup.set_classic_keys(true),
                    _ => (),
                }
            }
            group_replay = false;
        }

        let mut source_bounds: Option<crate::index_bounds::Bounds> = None;
        let secondary_hint = hint.secondary();
        let primary_plan = collection_source && !natural_hint && !secondary_hint;
        if primary_plan {
            for stage in &stages[..source_end] {
                let Stage::Match(query) = stage else {
                    break;
                };
                if let Some(next) = query.identifier_bounds()? {
                    source_bounds = Some(
                        source_bounds.map_or_else(|| next.clone(), |old| old.intersect(&next)),
                    );
                }
            }
            if source_bounds.is_some() {
                source_order = ScanOrder::Identifier(false);
            }
        }
        if !secondary_hint {
            for stage in &mut stages[..source_end] {
                if let Stage::Match(query) = stage {
                    query.prepare_expression_constants(source_bounds.is_some());
                }
            }
        }
        let query_plan = collection_source && source_end == stages.len();
        let source_branches = match (primary_plan, stages.first()) {
            (true, Some(Stage::Match(query))) if source_end != 0 => {
                let direction = source_plan.sort.and_then(|index| match &stages[index] {
                    Stage::Sort(sort) => sort.identifier_direction(),
                    _ => unreachable!(),
                });
                query.identifier_branches()?.map(|mut branches| {
                    for branch in &mut branches.branches {
                        if let Some(bounds) = source_bounds.as_ref() {
                            branch.bounds = branch.bounds.intersect(bounds);
                        }
                    }
                    let order = direction.map_or(
                        crate::index_branches::Order::Sequential,
                        crate::index_branches::Order::Sorted,
                    );
                    crate::index_branches::Cursor::new(branches, order)
                })
            }
            _ => None,
        };
        let source_batch_count = if stages[..source_end].iter().any(|stage| {
            matches!(stage, Stage::Limit(_))
                || matches!(stage, Stage::Sort(sort) if sort.top.is_some())
        }) {
            0
        } else {
            32
        };
        let source_trial = match (primary_plan, stages.first()) {
            (true, Some(Stage::Match(query))) if source_end != 0 => {
                let direction = source_plan.sort.and_then(|index| match &stages[index] {
                    Stage::Sort(sort) => sort.identifier_direction(),
                    _ => unreachable!(),
                });
                if source_plan.sort.is_some() && direction.is_none() {
                    None
                } else if let Some(plans) = query.identifier_trials()? {
                    use crate::plan_trial::{Cardinality, Executor, Output};
                    let mut cardinality = Vec::new();
                    let mut transform = None;
                    for stage in &stages[..source_end] {
                        match stage {
                            Stage::Skip(count) => cardinality.push(Cardinality::Skip(*count)),
                            Stage::Limit(count) => cardinality.push(Cardinality::Limit(*count)),
                            Stage::Sort(sort) => {
                                if let Some(count) = sort.top {
                                    cardinality.push(Cardinality::Limit(count));
                                }
                            }
                            Stage::Transform(value) => transform = Some(value.clone()),
                            _ => (),
                        }
                    }
                    let output = Output::Pipeline {
                        transform,
                        projection: source_plan.projection.clone(),
                        empty: source_plan.empty,
                        materialized: source_plan.materialized,
                        metadata: source_plan.metadata.clone(),
                    };
                    let cache_key = if hint.explicit() {
                        None
                    } else {
                        Some(crate::plan_cache::Key::new(
                            query,
                            output.cache_fields(),
                            direction,
                            false,
                        )?)
                    };
                    Some(Box::new(
                        Executor::with_output(plans, direction, output, cardinality)
                            .with_cache(cache_key)
                            .with_replay(group_replay),
                    ))
                } else {
                    None
                }
            }
            _ => None,
        };
        let mut native_group = false;
        let classic_group_input = stages.iter().enumerate().find_map(|(index, stage)| {
            match stage {
                Stage::Group(group) if !group.classic => native_group = true,
                // Count lowers to a native count group, which consumes no
                // payload fields from the preceding group.
                Stage::Count { .. } => native_group = false,
                Stage::Skip(0) => (),
                _ if native_group => return Some(index),
                _ => (),
            }
            None
        });
        let replaying = lookup_input_cache
            .as_ref()
            .is_some_and(source::LookupInputCache::ready);
        let mut pipeline = Self {
            stages,
            after: None,
            pending: None,
            cutoff: None,
            source_done: false,
            source_uuid: None,
            source_prefix: None,
            search,
            native_query: false,
            native_nested: false,
            finish: 0,
            done: false,
            first: true,
            query_plan,
            source_end,
            source_sort: source_plan.sort,
            source_sort_loaded: false,
            bounded_clustered_direction: None,
            source_order,
            source_identifier: None,
            source_bounds: source_bounds.map(Arc::new),
            source_match_in_branches: source_branches.is_some(),
            source_branches,
            source_trial,
            source_trial_work_limit: None,
            source_trial_works: 0,
            lookup_trial_rows: None,
            lookup_scan: None,
            secondary: None,
            distinct: None,
            secondary_hint,
            bucket_hint: None,
            api_strict: false,
            secondary_sorted: false,
            hinted: hint.explicit(),
            natural_hint,
            source_projection: source_plan.projection,
            source_materialized: source_plan.materialized,
            source_metadata: source_plan.metadata,
            source_batch: source::SourceBatch::new(source_plan.empty),
            source_batch_count,
            lookup_input_cache,
            group_replay,
            native_source_expressions: group_replay || native_count,
            native_stage_count,
            classic_group_input,
            explain_rows: None,
        };
        if replaying {
            pipeline.close_source(0);
        }
        // An empty draw never pulls its input, even in a facet or an
        // explain. Later stages can still produce output on end of input.
        if let Some(index) = pipeline
            .stages
            .iter()
            .rposition(|stage| matches!(stage, Stage::Sample(None)))
        {
            pipeline.close_source(index + 1);
            return Ok(pipeline);
        }
        if collection_source {
            pipeline.split_lookup_prefix()
        } else {
            Ok(pipeline)
        }
    }

    fn split_lookup_prefix(mut self) -> Result<Self> {
        let Some(join) = self
            .stages
            .iter()
            .position(|stage| matches!(stage, Stage::Lookup(lookup) if lookup.basic_query()))
        else {
            return Ok(self);
        };
        let mut end = join + 1;
        if !self.stages[..join]
            .iter()
            .any(|stage| matches!(stage, Stage::Group(_)))
        {
            while matches!(self.stages.get(end), Some(Stage::Skip(_) | Stage::Limit(_))) {
                end += 1;
            }
        }
        let residual = self.stages.split_off(end);
        self.native_query = true;
        self.source_batch_count = 1;
        if residual.is_empty() {
            return Ok(self);
        }
        // The child produces the executable prefix. The parent retains the
        // ordinary source queue so residual stages see buffered joined values.
        let cache = self.lookup_input_cache.take();
        let mut parent = Self::from_stages(residual, &Hint::None, false, 0)?;
        parent.lookup_input_cache = cache;
        self.native_nested = true;
        parent.source_prefix = Some(Box::new(self));
        Ok(parent)
    }

    fn apply(&mut self, value: Value, start: usize) -> Result<Option<Value>> {
        self.apply_with_storage(value, start, None)
    }

    fn apply_with_storage(
        &mut self,
        value: Value,
        start: usize,
        storage: Option<(&mut DocumentTransaction<'_>, &str)>,
    ) -> Result<Option<Value>> {
        let output = self.apply_range_with_storage(value, start, self.stages.len(), storage)?;
        if !self.query_plan && !self.native_query {
            if let Some(cutoff) = self.cutoff.filter(|index| *index >= self.source_end) {
                if self.stages[..=cutoff]
                    .iter()
                    .any(|stage| matches!(stage, Stage::LookupCache))
                {
                    if let Some(cache) = &mut self.lookup_input_cache {
                        cache.abandon_build();
                    }
                }
                self.source_batch.clear();
                for stage in &mut self.stages[..=cutoff] {
                    match stage {
                        Stage::Unpack(unpack) => unpack.clear(),
                        Stage::Unwind(unwind) => unwind.clear(),
                        Stage::Sort(sort) | Stage::Sample(Some(sort)) => sort.clear(),
                        Stage::Group(group) => group.clear(),
                        Stage::BucketAuto(bucket) => bucket.clear(),
                        Stage::Densify(densify) => densify.clear(),
                        Stage::Window(window) => window.clear(),
                        Stage::Lookup(lookup) => lookup.clear(),
                        Stage::GraphLookup(graph) => graph.clear(),
                        Stage::Facet(facet) => facet.clear(),
                        Stage::RankFusion(fusion) => fusion.clear(),
                        Stage::Union(union) => union.clear(),
                        _ => (),
                    }
                }
                self.close_source(cutoff + 1);
                self.cutoff = None;
            }
        }
        Ok(output)
    }

    fn next_expansion(
        &mut self,
        mut storage: Option<(&mut DocumentTransaction<'_>, &str)>,
    ) -> Result<Option<(usize, Value)>> {
        for (index, stage) in self.stages.iter_mut().enumerate().rev() {
            let next = match stage {
                Stage::Lookup(lookup) if lookup.unwinding() => {
                    let (tx, _) = storage.as_mut().ok_or_else(|| {
                        Error::unsupported("$lookup requires an aggregation storage context")
                    })?;
                    lookup.measured(|join| join.next_unwind(tx))?
                }
                Stage::Unpack(unpack) => unpack.next()?,
                Stage::Unwind(unwind) => unwind.next()?,
                Stage::Group(group) => group.next()?,
                Stage::BucketAuto(bucket) => bucket.next()?,
                Stage::Densify(densify) => densify.next()?,
                Stage::Window(window) => window.next()?,
                Stage::Facet(facet) => facet.next(),
                Stage::RankFusion(fusion) => fusion.next(),
                Stage::Sample(Some(sort)) => sort.next_sample()?,
                Stage::Union(union) => {
                    union.next(storage.as_mut().map(|(tx, db)| (&mut **tx, *db)))?
                }
                Stage::Sort(sort) if index >= self.source_end => sort.next()?,
                Stage::LookupCache => {
                    crate::session_cache::check_interrupt()?;
                    self.lookup_input_cache
                        .as_mut()
                        .filter(|cache| cache.ready())
                        .and_then(source::LookupInputCache::next)
                }
                _ => None,
            };
            if let Some(value) = next {
                return Ok(Some((index + 1, value)));
            }
        }
        Ok(None)
    }

    fn apply_range(&mut self, value: Value, start: usize, end: usize) -> Result<Option<Value>> {
        self.apply_range_with_storage(value, start, end, None)
    }

    fn apply_range_with_storage(
        &mut self,
        mut value: Value,
        start: usize,
        end: usize,
        mut storage: Option<(&mut DocumentTransaction<'_>, &str)>,
    ) -> Result<Option<Value>> {
        for (index, stage) in self.stages.iter_mut().enumerate().take(end).skip(start) {
            if let Some(rows) = &mut self.explain_rows {
                rows[index] += 1;
            }
            if self.classic_group_input == Some(index) {
                value = value.classic_group_copy()?;
            }
            match stage {
                Stage::GeoNear(_) => unreachable!("geoNear is a collection source"),
                Stage::LookupCache => self.lookup_input_cache.as_mut().unwrap().record(&value),
                // The left input passes through unchanged. Only its exhaustion
                // starts the right stream, including when the left was empty.
                Stage::Union(_) => (),
                Stage::Sample(sort) => {
                    if let Some(sort) = sort {
                        sample::push(sort, value)?;
                    }
                    return Ok(None);
                }
                Stage::Redact(redact) => match redact.apply(&value)? {
                    Some(output) => value = output.with_metadata(&value),
                    None => return Ok(None),
                },
                Stage::GraphLookup(graph) => {
                    let (tx, database) = storage.as_mut().ok_or_else(|| {
                        Error::unsupported("$graphLookup requires an aggregation storage context")
                    })?;
                    value = graph.apply(&value, tx, database)?;
                }
                Stage::Lookup(lookup) => {
                    let (tx, database) = storage.as_mut().ok_or_else(|| {
                        Error::unsupported("$lookup requires an aggregation storage context")
                    })?;
                    match lookup.measured(|join| join.apply(value, tx, database))? {
                        Some(output) => value = output,
                        None => return Ok(None),
                    }
                }
                Stage::RankFusion(fusion) => {
                    fusion.push(value)?;
                    return Ok(None);
                }
                Stage::Facet(facet) => {
                    match facet.push(value, storage.as_mut().map(|(tx, db)| (&mut **tx, *db)))? {
                        Some(output) => {
                            value = output;
                            self.cutoff = Some(self.cutoff.map_or(index, |old| old.max(index)));
                        }
                        None => return Ok(None),
                    }
                }
                Stage::Group(group) if self.distinct.is_some() && index == self.source_end => {
                    value = group.distinct_row(value)?;
                }
                Stage::Group(group) => {
                    group.push(value)?;
                    return Ok(None);
                }
                Stage::Densify(densify) => match densify.push(value)? {
                    Some(output) => value = output,
                    None => return Ok(None),
                },
                Stage::Window(window) => match window.push(value)? {
                    Some(output) => value = output,
                    None => return Ok(None),
                },
                Stage::BucketAuto(bucket) => {
                    bucket.push(value)?;
                    return Ok(None);
                }
                Stage::Sort(sort) => {
                    sort.push(value)?;
                    return Ok(None);
                }
                Stage::Unpack(unpack) => match unpack.start(value)? {
                    Some(output) => value = output,
                    None => return Ok(None),
                },
                Stage::MeasurementDistance(distance) => match distance.apply(value)? {
                    Some(output) => value = output,
                    None => return Ok(None),
                },
                Stage::Unwind(unwind) => match unwind.start(value)? {
                    Some(output) => value = output,
                    None => return Ok(None),
                },
                Stage::Transform(transform) => {
                    if self.source_materialized && index + 1 == self.source_end {
                        // Source predicates run over BSON before the projection
                        // constructs its reference document and field cache.
                        value.enable_cursor_cache();
                    }
                    let output = transform.apply(&value)?;
                    if self.source_materialized && index + 1 == self.source_end {
                        value = value.without_record_id();
                    }
                    value = output.with_metadata(&value);
                }
                Stage::Match(query) => {
                    if !(index == 0 && self.source_match_in_branches) && !query.matches(&value)? {
                        return Ok(None);
                    }
                }
                Stage::Skip(remaining) if *remaining != 0 => {
                    *remaining -= 1;
                    return Ok(None);
                }
                Stage::Skip(_) => (),
                Stage::Limit(remaining) => {
                    if *remaining == 0 {
                        return Ok(None);
                    }
                    *remaining -= 1;
                    if *remaining == 0 {
                        // The furthest exhausted stage also cuts off any
                        // intervening producers, including a lazy union.
                        self.cutoff = Some(self.cutoff.map_or(index, |old| old.max(index)));
                    }
                }
                Stage::Count { count, .. } => {
                    *count = count
                        .checked_add(1)
                        .ok_or_else(|| Error::new(15, "Overflow", "aggregation count overflow"))?;
                    return Ok(None);
                }
            }
        }
        if let Some(rows) = &mut self.explain_rows {
            rows[end] += 1;
        }
        Ok(Some(value))
    }

    fn emit(&mut self, value: Value, batch: &mut Batch) -> Result<()> {
        if let Rows::Values(rows) = &mut batch.rows {
            // A foreign pipeline passes shared intermediates to its consumer.
            // BSON depth and size limits apply at the client output boundary.
            if !batch.budget.accepts(value.bytes()) {
                self.pending = Some(value);
            } else {
                batch.budget.push(value.bytes());
                rows.push(value);
            }
            return Ok(());
        }
        if value.depth() > 200 {
            return Err(Error::new(
                15,
                "Overflow",
                "aggregate result exceeds the BSON nesting limit",
            ));
        }
        if value.bytes() > 125 * 1024 * 1024 {
            return Err(Error::new(
                13548,
                "Location13548",
                "aggregate result exceeds the BSON buffer limit",
            ));
        }
        // A terminal native prefix writes directly into the wire reply. Its
        // message-size failure occurs after advancing the retained cursor.
        // Residual classic stages construct and validate a BSON object first.
        if !self.native_query {
            value.validate_planned_document()?;
        }
        if !batch.budget.accepts(value.bytes()) {
            self.pending = Some(value);
        } else {
            batch.budget.push(value.bytes());
            let limit = if self.native_query {
                usize::MAX
            } else {
                crate::expression::MAX_RESULT_BYTES
            };
            let Bson::Document(document) = value.materialize(limit)? else {
                unreachable!("aggregation stages emit documents");
            };
            let Rows::Documents(rows) = &mut batch.rows else {
                unreachable!()
            };
            rows.push(document);
        }
        Ok(())
    }

    fn close_source(&mut self, finish: usize) {
        self.source_prefix = None;
        self.search = None;
        self.source_branches = None;
        self.source_trial = None;
        self.lookup_trial_rows = None;
        self.secondary = None;
        self.source_done = true;
        self.finish = self.finish.max(finish);
        self.after = None;
    }

    pub(crate) fn source_is_query_plan(&self) -> bool {
        self.query_plan
    }

    fn source_dropped(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<Error> {
        let message = if let Some(uuid) = self.source_uuid {
            let renamed = match tx
                .resolve_collection_name(database, &crate::index_catalog::Target::Uuid(uuid))
            {
                Ok(name) => name,
                Err(error) if error.code == 26 => None,
                Err(error) => return Err(error),
            };
            if let Some(name) = renamed.filter(|name| name != collection) {
                format!("collection renamed from '{database}.{collection}' to '{database}.{name}'. UUID {uuid}")
            } else {
                format!("collection dropped. UUID {uuid}")
            }
        } else {
            "collection was dropped or renamed".into()
        };
        let error = Error::new(175, "QueryPlanKilled", message);
        Ok(if self.native_query && !self.native_nested {
            error.before_execution()
        } else {
            error
        })
    }

    fn full_batch(&mut self, batch: Batch, first: bool) -> (Rows, bool) {
        // Pure skip/limit pipelines run as a source query on the reference.
        // getMore can observe that query's exhausted limit without reading
        // another row. The initial aggregate batch does not make this check.
        let unprojected = !self
            .stages
            .iter()
            .any(|stage| matches!(stage, Stage::Transform(_)));
        let unique = !self.hinted
            && (self.source_sort.is_none() || self.point_sort_elided())
            && matches!(self.stages.first(), Some(Stage::Match(query)) if
                (query.fast_point_id().is_some() && (unprojected || query.literal_id))
                || (unprojected && self.source_sort.is_none() && query.canonical_point_id().is_some()));
        let sorted_limit = !self.natural_hint && !self.secondary_hint && self.source_sort.is_some_and(|index| matches!(&self.stages[index], Stage::Sort(sort) if sort.identifier_limit_exhausted()));
        let text_drained = self.stages.len() == 1
            && self.source_batch.is_empty()
            && self
                .search
                .as_ref()
                .is_some_and(search::Search::trial_drained);
        if !first
            && self.pending.is_none()
            && (text_drained
                || self.query_plan
                    && (self.cutoff.is_some()
                        || unique
                        || sorted_limit
                        || self.secondary_limit_exhausted()
                        || self
                            .secondary
                            .as_ref()
                            .is_some_and(|source| source.trial_drained())
                        || self
                            .source_trial
                            .as_ref()
                            .is_some_and(|trial| trial.drained())))
        {
            self.close_source(self.stages.len());
            self.done = true;
        }
        (batch.rows, !self.done)
    }

    pub fn page(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        generation: Option<[u8; 12]>,
        limit: usize,
    ) -> Result<(Vec<Document>, bool)> {
        let (rows, more) = self.page_mode(tx, database, collection, generation, limit, false)?;
        Ok((rows.documents(), more))
    }

    // A classic foreign cursor buffers its query independently of the
    // consumer's one-row page. Already fetched rows survive catalog changes.
    fn buffered_query(self) -> Result<Self> {
        if !self.query_plan {
            return Ok(self);
        }
        let mut parent = Self::from_stages(Vec::new(), &Hint::None, false, 0)?;
        parent.source_batch_count = self.source_batch_count;
        parent.source_prefix = Some(Box::new(self));
        Ok(parent)
    }

    fn page_values(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        generation: Option<[u8; 12]>,
    ) -> Result<(Vec<Value>, bool)> {
        self.value_batch(tx, database, collection, generation, 1)
    }

    pub(crate) fn value_batch(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        generation: Option<[u8; 12]>,
        limit: usize,
    ) -> Result<(Vec<Value>, bool)> {
        let (rows, more) = self.page_mode(tx, database, collection, generation, limit, true)?;
        Ok((rows.values(), more))
    }

    fn page_mode(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        generation: Option<[u8; 12]>,
        limit: usize,
        internal: bool,
    ) -> Result<(Rows, bool)> {
        let first = std::mem::replace(&mut self.first, false);
        // A source missing at cursor creation remains empty after later creates.
        // A drained source no longer depends on the collection's incarnation.
        if (((self.query_plan || self.search.is_some()) && !self.source_done)
            || (self.native_query && !self.done))
            && generation.is_some()
        {
            let identity = tx.collection_scan_identity(database, collection)?;
            if identity.map(|(id, _)| id) != generation {
                return Err(self.source_dropped(tx, database, collection)?);
            }
            if let Some((_, id)) = identity {
                if self.source_identifier.is_some_and(|old| old != id) {
                    return Err(Error::index_dropped("_id_"));
                }
                if first && self.index_for_stats(id) == Some(id) {
                    self.source_identifier = Some(id);
                }
            }
        }
        if let Some(source) = &mut self.search {
            source.resolve(
                tx,
                database,
                collection,
                &Hint::None,
                self.api_strict,
                &self.stages,
            )?;
            source.validate(tx, database, collection)?;
        }
        if self.native_query && !self.done && generation.is_some() {
            for stage in &self.stages {
                if let Stage::Lookup(lookup) = stage {
                    lookup.validate(tx, database).map_err(|error| {
                        if !self.native_nested && error.code == 175 {
                            error.before_execution()
                        } else {
                            error
                        }
                    })?;
                }
            }
        }
        if self.query_plan && !self.source_done {
            if let Some(secondary) = &self.secondary {
                secondary.validate(tx, database, collection)?;
            }
        }
        if first && generation.is_some() {
            self.validate_open_groups()?;
        }
        if generation.is_some() {
            if let Some(secondary) = &mut self.secondary {
                secondary.prepare(tx, database, collection)?;
            }
            if let Some(trial) = &mut self.source_trial {
                trial.prepare(tx, database, collection)?;
            }
        }
        if limit == 0 {
            return Ok((Rows::new(internal), !self.done));
        }
        let mut batch = Batch {
            rows: Rows::new(internal),
            budget: crate::cursor_batch::Budget::aggregate(first),
            limit,
        };
        if let Some(value) = self.pending.take() {
            self.emit(value, &mut batch)?;
        }
        if batch.full() {
            return Ok(self.full_batch(batch, first));
        }
        if self.query_plan {
            if let Some((mut rows, eof)) = self.lookup_trial_rows.take() {
                while let Some(value) = rows.pop_front() {
                    self.emit(value, &mut batch)?;
                    if batch.full() || self.pending.is_some() {
                        self.lookup_trial_rows = Some((rows, eof));
                        return Ok(self.full_batch(batch, first));
                    }
                }
                if eof {
                    self.close_source(self.source_end);
                }
            }
        }
        if !self.query_plan {
            self.consume_source(tx, database, collection, generation, &mut batch)?;
            if batch.full() || self.pending.is_some() {
                return Ok(self.full_batch(batch, first));
            }
        } else if self.source_trial.is_some() && !self.source_done {
            if generation.is_none() {
                self.close_source(self.source_end);
            } else {
                loop {
                    crate::session_cache::check_interrupt()?;
                    let Some(value) = self
                        .source_trial
                        .as_mut()
                        .unwrap()
                        .next(tx, database, collection)?
                    else {
                        self.close_source(self.source_end);
                        break;
                    };
                    self.emit(value, &mut batch)?;
                    if batch.full() || self.pending.is_some() {
                        return Ok(self.full_batch(batch, first));
                    }
                }
            }
        } else if self.secondary.is_some()
            && !self.source_done
            && (self.source_sort.is_none() || self.secondary_sorted)
        {
            self.consume_secondary_query(tx, &mut batch)?;
            if batch.full() || self.pending.is_some() {
                return Ok(self.full_batch(batch, first));
            }
        } else if self.source_sort.is_some() && !self.source_done {
            self.consume_query_sort(tx, database, collection, generation, &mut batch)?;
            if batch.full() || self.pending.is_some() {
                return Ok(self.full_batch(batch, first));
            }
        } else if !self.source_done {
            if let Some(cutoff) = self.cutoff {
                self.close_source(cutoff + 1);
            } else if generation.is_none() {
                self.close_source(0);
            } else {
                let exhausted =
                    self.visit_source_rows(tx, database, collection, |pipe, key, document, id| {
                        let output = pipe.apply(pipe.collection_row(document, id)?, 0)?;
                        pipe.after = Some(key.to_vec());
                        if let Some(value) = output {
                            pipe.emit(value, &mut batch)?;
                        }
                        Ok(!batch.full() && pipe.pending.is_none() && pipe.cutoff.is_none())
                    })?;
                // Do not ask for EOF after satisfying a batch. The reference
                // keeps that cursor and its collection dependency until getMore.
                if batch.full() || self.pending.is_some() {
                    return Ok(self.full_batch(batch, first));
                }
                if exhausted {
                    self.close_source(0);
                } else if let Some(cutoff) = self.cutoff {
                    self.close_source(cutoff + 1);
                }
            }
        }
        self.finish_batch(batch, first, Some((tx, database)))
    }

    fn validate_open_groups(&self) -> Result<()> {
        if let Some(prefix) = &self.source_prefix {
            prefix.validate_open_groups()?;
        }
        for stage in &self.stages {
            if let Stage::Group(group) = stage {
                group.validate_open()?;
            }
        }
        Ok(())
    }

    fn finish_batch(
        &mut self,
        mut batch: Batch,
        first: bool,
        mut storage: Option<(&mut DocumentTransaction<'_>, &str)>,
    ) -> Result<(Rows, bool)> {
        loop {
            crate::session_cache::check_interrupt()?;
            if let Some((start, value)) =
                self.next_expansion(storage.as_mut().map(|(tx, db)| (&mut **tx, *db)))?
            {
                if let Some(value) = self.apply_with_storage(
                    value,
                    start,
                    storage.as_mut().map(|(tx, db)| (&mut **tx, *db)),
                )? {
                    self.emit(value, &mut batch)?;
                }
                if batch.full() || self.pending.is_some() {
                    return Ok(self.full_batch(batch, first));
                }
                continue;
            }
            if self.finish >= self.stages.len() {
                break;
            }
            let index = self.finish;
            self.finish += 1;
            match &mut self.stages[index] {
                Stage::Sort(sort) | Stage::Sample(Some(sort)) => sort.finish()?,
                Stage::Group(group) => group.finish()?,
                Stage::BucketAuto(bucket) => bucket.finish()?,
                Stage::Densify(densify) => densify.finish()?,
                Stage::Window(window) => window.finish()?,
                Stage::RankFusion(fusion) => fusion.finish()?,
                Stage::Union(union) => {
                    union.start(storage.as_mut().map(|(tx, db)| (&mut **tx, *db)))?
                }
                Stage::Facet(facet) => {
                    facet.finish(storage.as_mut().map(|(tx, db)| (&mut **tx, *db)))?
                }
                Stage::Lookup(lookup) => lookup.clear(),
                Stage::GraphLookup(graph) => graph.clear(),
                Stage::GeoNear(_) => unreachable!("geoNear is a collection source"),
                Stage::LookupCache => self.lookup_input_cache.as_mut().unwrap().complete(),
                _ => (),
            }
            if let Stage::Count { field, count } = &self.stages[index] {
                if *count != 0 {
                    let count = if let Ok(value) = i32::try_from(*count) {
                        Bson::Int32(value)
                    } else if let Ok(value) = i64::try_from(*count) {
                        Bson::Int64(value)
                    } else {
                        Bson::Double(*count as f64)
                    };
                    let value = Value::object(vec![(field.clone(), Value::from_bson(count)?)]);
                    if let Some(value) = self.apply_with_storage(
                        value,
                        index + 1,
                        storage.as_mut().map(|(tx, db)| (&mut **tx, *db)),
                    )? {
                        self.emit(value, &mut batch)?;
                    }
                    if batch.full() || self.pending.is_some() {
                        return Ok(self.full_batch(batch, first));
                    }
                }
            }
        }
        self.done = true;
        Ok((batch.rows, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::doc;

    #[test]
    fn text_disjunction_restriction_belongs_to_the_match_stage() {
        let text = doc! {"$text": {"$search": "green"}};
        let branch = doc! {"$or": [{"$and": [text.clone(), {"flag": 1}]}, {"_id": 5}]};
        for query in [branch.clone(), doc! {"$and": [{"other": 1}, branch]}] {
            assert!(Query::parse(&query).is_ok());
            let stages = [Bson::Document(doc! {"$match": query})];
            assert!(Pipeline::parse_stages(&stages, &Context::default(), false, true).is_err());
        }
        let unrelated = doc! {"$and": [text, {"$or": [{"_id": 2}, {"_id": 3}]}]};
        let stages = [Bson::Document(doc! {"$match": unrelated})];
        assert!(Pipeline::parse_stages(&stages, &Context::default(), false, true).is_ok());
    }

    #[test]
    fn leading_text_match_plans_an_indexed_union_and_rejects_unindexed_branches() {
        use crate::{document, storage::Store};
        let engine = document::Engine::new(Store::in_memory().unwrap());
        let mut context = document::Context::new(engine).unwrap();
        let mut run = |mut cmd: Document| {
            cmd.insert("$db", "catalogue");
            context.execute(&cmd, 7)
        };
        for command in [
            doc! {"insert":"books","documents":[
            {"_id":14,"title":"astronomy"}, {"_id":27,"title":"navigation"},
            {"_id":36,"title":"botany"}]},
            doc! {"createIndexes":"books","indexes":[{"name":"title_search","key":{"title":"text"}}]},
        ] {
            assert_eq!(run(command).get_f64("ok"), Ok(1.0));
        }
        let mut search = |branch: Document| {
            run(doc! {
                "aggregate":"books","cursor":{},"pipeline":[
                    {"$match":{"$or":[{"$text":{"$search":"astronomy"}},branch]}},
                    {"$sort":{"_id":1}}, {"$project":{"_id":1}}]
            })
        };
        for (branch, expected) in [
            (doc! {"_id":27}, vec![doc! {"_id":14}, doc! {"_id":27}]),
            (doc! {"_id":14}, vec![doc! {"_id":14}]),
        ] {
            let reply = search(branch);
            let batch = reply
                .get_document("cursor")
                .unwrap()
                .get_array("firstBatch")
                .unwrap();
            assert_eq!(
                batch,
                &expected.into_iter().map(Bson::Document).collect::<Vec<_>>()
            );
        }
        assert_eq!(search(doc! {"edition":4}).get_i32("code"), Ok(291));
        let view = run(doc! {
            "create":"selected","viewOn":"books","pipeline":[{"$match":{"$and":[
                {"_id":{"$gte":14}},
                {"$or":[{"$text":{"$search":"navigation"}},{"_id":36}]}
            ]}}]
        });
        assert_eq!(view.get_f64("ok"), Ok(1.0), "{view:?}");
        let result = run(doc! {"find":"selected","projection":{"_id":1},"sort":{"_id":1}});
        let batch = result
            .get_document("cursor")
            .unwrap()
            .get_array("firstBatch")
            .unwrap();
        assert_eq!(
            batch,
            bson::bson!([{"_id":27},{"_id":36}]).as_array().unwrap()
        );
        let expression = run(doc! {"aggregate":"books","cursor":{},"pipeline":[
            {"$match":{"$expr":{"$or":[{"$text":{"$search":"botany"}},false]}}}
        ]});
        assert_eq!(expression.get_i32("code"), Ok(168));
    }

    #[test]
    fn random_filter_replays_cached_prefix_instead_of_rescanning_source() {
        let directory = tempfile::tempdir().unwrap();
        let store = crate::storage::Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        for prefix in [doc! {"$sort":{"_id":1}}, doc! {"$set":{"extra":42}}] {
            for bound in [false, true] {
                for split in [false, true] {
                    let document = doc! {"_id":10, "key":1, "extra":42};
                    let cached = Value::from_document(document.clone()).unwrap();
                    let mut cache = source::LookupInputCache::default();
                    cache.start();
                    cache.record(&cached);
                    cache.complete();
                    let names = if bound {
                        vec!["unused".into()]
                    } else {
                        Vec::new()
                    };
                    let expression = doc! {"$lt":[{"$rand":{}},1]};
                    let filter = if split {
                        doc! {"extra":42, "key":1, "$expr":expression}
                    } else {
                        doc! {"$expr":expression}
                    };
                    let mut pipeline = Pipeline::parse_lookup(
                        &[prefix.clone().into(), doc! {"$match":filter}.into()],
                        &Context::default(),
                        false,
                        vec![false, true],
                        cache,
                        &names,
                        None,
                    )
                    .unwrap();
                    store
                        .transaction(&mut worker, |tx| {
                            let (rows, more) = pipeline.page(tx, "test", "empty", None, 101)?;
                            assert!(!more);
                            assert_eq!(rows, vec![document.clone()]);
                            Ok(())
                        })
                        .unwrap();
                }
            }
        }
    }

    #[test]
    fn expired_foreign_cache_replay_does_not_consume_rows() {
        let directory = tempfile::tempdir().unwrap();
        let store = crate::storage::Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let registry = crate::operation::Registry::new("test:1".into());
        let client = registry.connect(1, None).unwrap();
        let mut context = Context::default();
        context.bind_lookup(
            &"x".into(),
            Some(Value::from_bson(Bson::Boolean(false)).unwrap()),
        );
        let first = Value::from_document(doc! {"_id":1}).unwrap();
        let mut cache = source::LookupInputCache::default();
        cache.start();
        cache.record(&first);
        cache.record(&Value::from_document(doc! {"_id":2}).unwrap());
        cache.complete();
        let mut pipeline = Pipeline::parse_lookup(
            &[
                doc! {"$sort":{"_id":1}}.into(),
                doc! {"$limit":2}.into(),
                doc! {"$match":{"$expr":{"$cond":[true,true,"$$x"]}}}.into(),
                doc! {"$count":"n"}.into(),
            ],
            &context,
            true,
            vec![false, false, true, false],
            cache,
            &["x".into()],
            None,
        )
        .unwrap();
        // The correlated filter folds away, leaving only a count after the
        // cache. No expression or matcher remains to check interruption.
        assert!(matches!(
            pipeline.stages.as_slice(),
            [Stage::LookupCache, Stage::Count { .. }]
        ));
        store
            .transaction(&mut worker, |tx| {
                let _scope = client.begin(&doc! {"aggregate":"rows","$db":"test"})?;
                crate::operation::set_deadline(Some(std::time::Instant::now()));
                assert_eq!(
                    pipeline
                        .page_values(tx, "test", "rows", None)
                        .err()
                        .unwrap()
                        .code,
                    50
                );
                assert_eq!(
                    pipeline
                        .lookup_input_cache
                        .as_mut()
                        .unwrap()
                        .next()
                        .unwrap()
                        .identity(),
                    first.identity()
                );
                assert!(matches!(pipeline.stages[1], Stage::Count { count: 0, .. }));
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn count_results_promote_at_integer_boundaries_and_finish_once() {
        let directory = tempfile::tempdir().unwrap();
        let store = crate::storage::Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        for (count, expected) in [
            (i32::MAX as u64, Bson::Int32(i32::MAX)),
            (i32::MAX as u64 + 1, Bson::Int64(i64::from(i32::MAX) + 1)),
            (i64::MAX as u64, Bson::Int64(i64::MAX)),
            (
                i64::MAX as u64 + 1,
                Bson::Double((i64::MAX as u64 + 1) as f64),
            ),
        ] {
            let mut pipeline = Pipeline::parse(
                &[Bson::Document(doc! { "$count": "n" })],
                &Context::default(),
                true,
                &Hint::None,
            )
            .unwrap();
            let Stage::Count {
                count: accumulated, ..
            } = &mut pipeline.stages[0]
            else {
                unreachable!()
            };
            *accumulated = count;
            let (rows, more) = store
                .transaction(&mut worker, |tx| pipeline.page(tx, "test", "rows", None, 1))
                .unwrap();
            assert_eq!(rows, [doc! { "n": expected }]);
            assert!(more);
            let (rows, more) = store
                .transaction(&mut worker, |tx| pipeline.page(tx, "test", "rows", None, 1))
                .unwrap();
            assert!(rows.is_empty());
            assert!(!more);
        }
    }
}
