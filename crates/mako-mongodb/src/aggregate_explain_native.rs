//! Group stages that execute inside the query plan. Drain each blocking
//! operator completely even when a later cursor consumer needs fewer rows.
use super::*;
use crate::aggregate::grouping::Grouping;

#[path = "aggregate_explain_slots.rs"]
mod slots;

enum Operator {
    Aggregate(Box<Grouping>),
    Count(bson::FieldName),
}

struct Group {
    op: Operator,
    spec: Document,
    input: u64,
    returned: u64,
    node: i32,
}

impl Group {
    fn new(stage: Stage, execute: bool) -> Result<Self> {
        let (op, mut spec) = match stage {
            Stage::Group(mut g) => {
                if g.classic {
                    g.set_classic(false);
                }
                let spec = g.describe(execute)?;
                (Operator::Aggregate(g), spec)
            }
            Stage::Count { field, .. } => {
                let spec = Grouping::describe_count(&field, None);
                (Operator::Count(field), spec)
            }
            _ => unreachable!("native grouping stage"),
        };
        let Bson::Document(spec) = spec.remove("$group").unwrap() else {
            unreachable!()
        };
        Ok(Self {
            op,
            spec,
            input: 0,
            returned: 0,
            node: 0,
        })
    }

    fn push(&mut self, row: Option<Value>) -> Result<()> {
        self.input += 1;
        if let Operator::Aggregate(group) = &mut self.op {
            group.push(row.unwrap_or_else(|| Value::object(Vec::new())))?;
        }
        Ok(())
    }

    fn finish(&mut self, mut output: impl FnMut(Value) -> Result<()>) -> Result<()> {
        match &mut self.op {
            Operator::Count(field) => {
                if self.input > 0 {
                    output(Value::object(vec![(
                        field.clone(),
                        Value::from_bson(number(self.input))?,
                    )]))?;
                    self.returned = 1;
                }
            }
            Operator::Aggregate(group) => {
                group.finish()?;
                while let Some(value) = group.next()? {
                    output(value)?;
                    self.returned += 1;
                }
            }
        }
        Ok(())
    }
}

impl Pipeline {
    fn elide_projection(&mut self, plan: &Plan) -> bool {
        if self.source_projection.is_some() {
            return true;
        }
        let Some(project) = &plan.projection else {
            return false;
        };
        if project.kind != "PROJECTION_SIMPLE" || !project.projection.inclusion() {
            return false;
        }
        let mut deps = crate::expression::Dependencies::default();
        if let Stage::Group(group) = &mut self.stages[self.source_end] {
            group.dependencies(&mut deps);
        }
        !deps.whole
            && deps.paths.iter().all(|path| {
                path.first()
                    .is_some_and(|field| project.spec.get(field) == Some(&Bson::Boolean(true)))
            })
    }

    pub(super) fn explain_groups(
        mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        request: &Request,
        (mut plan, mut winner): (Plan, Option<trial::Winner>),
        (parsed, filtered): (Document, bool),
        terminal: Option<Document>,
    ) -> Result<Document> {
        let start = Instant::now();
        let execute = request.verbosity != Verbosity::QueryPlanner;
        let count = self.native_group_count;
        let end = self.source_end + count;
        let implicit = self.elide_projection(&plan);
        let mut groups = self
            .stages
            .drain(self.source_end..end)
            .map(|s| Group::new(s, execute))
            .collect::<Result<Vec<_>>>()?;
        self.finish = self.finish.saturating_sub(count);
        let logical = slots::logical(&plan, &mut groups, implicit);
        let mut tail = self.prepare_explain_stages(request, terminal)?;
        let projected = match &groups.last().unwrap().op {
            Operator::Count(field) => Some(field.clone()),
            _ => None,
        };
        let residual = request.nested || projected.is_some() || !tail.is_empty();
        if residual {
            plan.source.cursor_access(tx, ns)?;
        }
        let mut metrics = Metrics::default();
        let mut failure = None;
        if execute {
            failure = self
                .run_groups(
                    tx,
                    ns,
                    (&mut plan, winner.as_mut()),
                    &mut groups,
                    &mut metrics,
                    residual,
                )
                .err();
            if residual {
                if let Some(e) = failure.take() {
                    return Err(e);
                }
            }
        }
        let rendered = slots::render(logical, &groups, &metrics, residual);
        let mut reply = Response::plan(request, ns, Some(parsed), filtered, start, rendered.plan);
        reply.native_pipeline();
        if execute {
            reply.execution(
                &metrics.read,
                groups.last().unwrap().returned,
                rendered.execution,
                failure,
            );
        }
        if let Some(winner) = winner {
            winner.record(&mut reply);
        }
        if !residual {
            reply.optimized_pipeline();
            return Ok(reply.finish());
        }
        self.finish_descriptions(&mut tail, request, Some((tx, ns.0)))?;
        if let Some(field) = projected {
            let mut rows = self.explain_rows.take().map(Vec::from);
            Self::count_projection(&mut tail, &mut rows, 0, &field);
            self.explain_rows = rows.map(Vec::into_boxed_slice);
        }
        Ok(reply.pipeline(
            tail,
            self.explain_rows.as_deref(),
            start.elapsed().as_millis() as i64,
        ))
    }

    fn run_groups(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        (plan, winner): (&mut Plan, Option<&mut trial::Winner>),
        groups: &mut [Group],
        metrics: &mut Metrics,
        residual: bool,
    ) -> Result<()> {
        if let Some(winner) = winner {
            winner.drain(tx, metrics, |_, row| groups[0].push(Some(row)))?;
        } else {
            plan.source.prepare_point_seeks();
            if plan.limit == Some(0) && plan.skip != 0 {
                // The slot-based executor opens the skip and consumes
                // its input even when no row can reach the group.
                plan.limit = Some(plan.skip);
                plan.skip = 0;
                plan.skip_keys = 0;
                plan.run(tx, ns, metrics, false, |_, _| Ok(()))?;
                metrics.returned = 0;
            } else {
                plan.run(tx, ns, metrics, false, |_, row| groups[0].push(row))?;
            }
        }
        // The native index seek counts reads separately from keys. In
        // particular, the read that reached EOF did not examine a key.
        if plan.source.count_scan() && !metrics.read.stopped {
            metrics.read.keys = metrics.read.keys.saturating_sub(1);
        } else if plan.source.record_scan() {
            // A native clustered seek applies the end key before the
            // group sees the next physical record.
            metrics.read.docs = metrics.read.visited;
        }
        for index in 1..groups.len() {
            let (before, after) = groups.split_at_mut(index);
            before[index - 1].finish(|row| after[0].push(Some(row)))?;
        }
        groups.last_mut().unwrap().finish(|row| {
            if residual && self.needs_input() {
                self.feed_explain(Some(row), Some((tx, ns.0)))?;
            }
            Ok(())
        })?;
        if residual {
            self.feed_explain(None, Some((tx, ns.0)))?;
        }
        Ok(())
    }
}
