//! Stream the native query prefix through equality joins and blocking nodes.
use super::*;
use crate::aggregate::grouping::Grouping;

#[path = "aggregate_explain_slots.rs"]
mod slots;

enum Operator {
    Aggregate(Box<Grouping>),
    Count(bson::FieldName),
    Lookup(Box<lookup::Lookup>),
}

struct Node {
    op: Operator,
    spec: Document,
    input: u64,
    returned: u64,
    node: i32,
}

impl Node {
    fn new(stage: Stage, execute: bool, db: &str) -> Result<Self> {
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
            Stage::Lookup(mut join) => {
                let spec = join.native_plan(db, execute);
                (Operator::Lookup(join), spec)
            }
            _ => unreachable!("native stage"),
        };
        if let Some(Bson::Document(group)) = spec.remove("$group") {
            spec = group;
        }
        Ok(Self {
            op,
            spec,
            input: 0,
            returned: 0,
            node: 0,
        })
    }

    fn finish(&mut self, mut output: impl FnMut(Value) -> Result<()>) -> Result<()> {
        match &mut self.op {
            Operator::Lookup(_) => (),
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
    // Source planning resolves views. Only then can we extend the
    // executable group prefix through one or more equality lookups.
    pub(super) fn extend_native_prefix(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        db: &str,
    ) -> Result<()> {
        let start = self.source_end + self.native_stage_count;
        if !matches!(self.stages.get(start),Some(Stage::Lookup(l)) if l.basic_query()) {
            return Ok(());
        }
        for stage in &mut self.stages[start..] {
            match stage {
                Stage::Lookup(join) => {
                    join.set_classic_keys(false);
                    if !join.basic_query() {
                        break;
                    }
                    join.prepare(tx, db)?;
                    if !join.basic_query() {
                        break;
                    }
                }
                Stage::Group(group) if !group.requires_classic() => (),
                Stage::Count { .. } => {
                    self.native_stage_count += 1;
                    break;
                }
                _ => break,
            }
            self.native_stage_count += 1;
        }
        Ok(())
    }

    fn elide_projection(&mut self, plan: &Plan) -> bool {
        if matches!(self.stages[self.source_end], Stage::Lookup(_)) {
            return false;
        }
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

    pub(super) fn explain_native(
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
        let count = self.native_stage_count;
        let end = self.source_end + count;
        let implicit = self.elide_projection(&plan);
        let mut nodes = self
            .stages
            .drain(self.source_end..end)
            .map(|s| Node::new(s, execute, ns.0))
            .collect::<Result<Vec<_>>>()?;
        self.finish = self.finish.saturating_sub(count);
        let missing = matches!(plan.access, Access::Empty)
            && tx.collection_scan_identity(ns.0, ns.1)?.is_none();
        let logical = slots::logical(&plan, &mut nodes, implicit, missing);
        let mut tail = self.prepare_explain_stages(request, terminal)?;
        let projected = match &nodes.last().unwrap().op {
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
                .run_native(
                    tx,
                    ns,
                    (&mut plan, winner.as_mut()),
                    &mut nodes,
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
        let rendered = slots::render(logical, &nodes, &metrics, residual);
        let mut reply = Response::plan(request, ns, Some(parsed), filtered, start, rendered.plan);
        reply.native_pipeline();
        if execute {
            for node in &nodes {
                if let Operator::Lookup(join) = &node.op {
                    let (docs, keys, _) = join.native_stats();
                    metrics.read.docs += docs;
                    metrics.read.keys += keys;
                }
            }
            reply.execution(
                &metrics.read,
                nodes.last().unwrap().returned,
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

    // Only blocking operators suspend delivery. Once they finish,
    // their rows continue at the next operator in the same pipeline.
    fn deliver_native(
        &mut self,
        nodes: &mut [Node],
        mut storage: Option<&mut DocumentTransaction<'_>>,
        db: &str,
        mut row: Option<Value>,
        residual: bool,
    ) -> Result<()> {
        for node in nodes {
            node.input += 1;
            match &mut node.op {
                Operator::Count(_) => return Ok(()),
                Operator::Aggregate(group) => {
                    return group.push(row.unwrap_or_else(|| Value::object(Vec::new())))
                }
                Operator::Lookup(join) => {
                    let input = row.take().unwrap_or_else(|| Value::object(Vec::new()));
                    let tx = storage
                        .as_deref_mut()
                        .expect("lookup needs the read transaction");
                    row = join.measured(|join| join.apply(input, tx, db))?;
                    if row.is_none() {
                        return Ok(());
                    }
                    node.returned += 1;
                }
            }
        }
        if residual && self.needs_input() {
            self.feed_explain(row, storage.map(|tx| (tx, db)))?;
        }
        Ok(())
    }

    fn run_native(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        (plan, winner): (&mut Plan, Option<&mut trial::Winner>),
        nodes: &mut [Node],
        metrics: &mut Metrics,
        residual: bool,
    ) -> Result<()> {
        let mut nested = self.reads_foreign();
        for node in nodes.iter_mut().filter(|node| node.node != 0) {
            if let Operator::Lookup(join) = &mut node.op {
                join.open_native(tx, ns.0)?;
                nested = true;
            }
        }
        if let Some(winner) = winner {
            winner.drain(tx, metrics, |tx, row| {
                self.deliver_native(nodes, Some(tx), ns.0, Some(row), residual)
            })?;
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
                plan.run(tx, ns, metrics, nested, |tx, row| {
                    self.deliver_native(nodes, tx, ns.0, row, residual)
                })?;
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
        for index in 0..nodes.len() {
            let (before, after) = nodes.split_at_mut(index + 1);
            before[index]
                .finish(|row| self.deliver_native(after, Some(tx), ns.0, Some(row), residual))?;
        }
        if residual {
            self.feed_explain(None, Some((tx, ns.0)))?;
        }
        Ok(())
    }
}
