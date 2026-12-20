//! Text and ordinary index branches are disjoint scans. Deduplicate only
//! after each branch has verified its own predicates. A document rejected
//! by a phrase test can still be returned by another index.
use super::*;
use crate::{
    explain::read::Delivery,
    record_set::RecordSet,
    secondary_scan::{needs_score, Index, TextInput},
    text_search::{Alternative, Scan},
};

#[path = "aggregate_explain_text_trials.rs"]
mod trials;

pub(crate) struct TextFind {
    pub index: Index,
    pub scan: Scan,
    pub query: Query,
    pub projection: Projection,
    pub allow_disk: bool,
    pub return_key: bool,
    pub skip: u64,
    pub limit: Option<u64>,
}

impl TextFind {
    pub(crate) fn explain(
        mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        request: &Request,
    ) -> Result<Document> {
        let started = Instant::now();
        let fields = request
            .command
            .get_document("projection")
            .ok()
            .filter(|d| !d.is_empty());
        let pattern = request
            .command
            .get_document("sort")
            .ok()
            .filter(|d| !d.is_empty());
        let scored = fields.is_some_and(|d| d.values().any(needs_score))
            || pattern.is_some_and(|d| d.values().any(needs_score));
        let sort = if let Some(pattern) = pattern {
            let context = Context::default().with_text_score(true);
            let mut sort = Sorting::parse_stage(
                &Bson::Document(pattern.clone()),
                self.allow_disk,
                Some(&context),
            )?;
            sort.top = self.limit.and_then(|n| n.checked_add(self.skip));
            Some(Box::new(sort))
        } else {
            None
        };
        let mut projection = if self.return_key {
            Some(Project {
                projection: self.projection,
                spec: Document::new(),
                kind: "RETURN_KEY",
                before_sort: false,
            })
        } else if let Some(fields) = fields {
            let before_sort = self.limit.is_none()
                && !scored
                && sort
                    .as_ref()
                    .and_then(|s| s.index_pattern())
                    .is_some_and(|s| self.projection.can_project_before_sort(&s.fields));
            let kind = if self.projection.explain_simple() {
                "PROJECTION_SIMPLE"
            } else {
                "PROJECTION_DEFAULT"
            };
            Some(Project {
                projection: self.projection,
                spec: fields.clone(),
                kind,
                before_sort,
            })
        } else {
            None
        };
        let access = TextSource {
            index: self.index,
            scan: self.scan,
            scored,
            native: false,
            deadline: request.deadline,
        }
        .access(&mut self.query, &mut projection, sort.as_deref(), false)?;
        let parsed = self.query.explain_secondary_parsed()?;
        let mut plan = Plan {
            access,
            source: Source::eof(),
            query: self.query,
            projection,
            skip: self.skip,
            skip_keys: 0,
            limit: self.limit.filter(|_| sort.is_none()),
            sort,
            sort_from_keys: false,
        };
        let reply = Response::plan(request, ns, Some(parsed), false, started, plan.render(None));
        plan.finish(tx, ns, request, reply)
    }
}

pub(super) struct TextSource {
    pub(super) index: Index,
    pub(super) scan: Scan,
    pub(super) scored: bool,
    pub(super) native: bool,
    pub(super) deadline: Option<Instant>,
}

struct Branch {
    source: Source,
    query: Query,
    fetched: bool,
}

pub(super) struct Union {
    text: TextInput,
    competition: Option<Box<[Index; 2]>>,
    predicate: Query,
    branches: Vec<Branch>,
    outer: Query,
    filter: Document,
    pub(super) subplan: bool,
    pub(super) fetch_late: bool,
    pub(super) sort_default: bool,
    fetch: bool,
    native: bool,
}

impl TextSource {
    pub(super) fn access(
        self,
        query: &mut Query,
        projection: &mut Option<Project>,
        sort: Option<&Sorting>,
        empty: bool,
    ) -> Result<Access> {
        let Self {
            index,
            scan,
            scored,
            native,
            deadline,
        } = self;
        if query.text_alternatives().is_empty() {
            return Ok(Access::Text(Box::new(TextInput::new(
                index, scan, query, scored, native, deadline,
            )?)));
        }
        let (predicate, queries, outer) = query.split_text_or()?;
        let mut scan = scan;
        let competition = scan.competition.take();
        let mut alternatives = scan.into_alternatives();
        let scan = Scan::new(
            &predicate,
            &index,
            predicate.text_prefix(&index.spec)?.unwrap_or_default(),
            Default::default(),
        )?;
        let text = TextInput::new(index, scan, &predicate, scored, native, deadline)?;
        let mut branches = Vec::new();
        let mut keys = Vec::new();
        for mut query in queries {
            let access = alternatives.pop_front().expect("planned text alternative");
            let mut source = match access {
                Alternative::Primary(_) => Source::identifier(
                    &query,
                    query.identifier_bounds()?.expect("primary bounds"),
                    false,
                )?,
                Alternative::Secondary(index, _) => {
                    if !index.dedup() {
                        query = query
                            .text_branch_bounds(&outer, index.spec.get_document("key").unwrap());
                    }
                    Source::secondary(&query, index, false)?
                }
            };
            if native {
                source.prepare_point_seeks();
            }
            let root = source.render(None);
            let fetched = root.contains_key("filter");
            if !fetched {
                let scan = root.get_document("inputStage").unwrap_or(&root);
                keys.push(scan.get_document("keyPattern").unwrap().clone());
            }
            branches.push(Branch {
                source,
                query,
                fetched,
            });
        }
        let filter = outer.explain_secondary_parsed()?;
        let covered = |key: &bson::FieldName| keys.iter().all(|d| d.contains_key(key));
        let sort_keys = sort.is_none_or(|s| s.diagnostic_pattern().keys().all(covered));
        let projection_keys = empty
            || projection.as_ref().is_some_and(|p| {
                if p.kind == "RETURN_KEY" {
                    return true;
                }
                let mut inclusion = false;
                let fields = p.spec.iter().all(|(key, value)| {
                    if needs_score(value) {
                        return true;
                    }
                    if key == "_id" && matches!(value, Bson::Boolean(false) | Bson::Int32(0)) {
                        return true;
                    }
                    inclusion = true;
                    covered(key) && matches!(value, Bson::Boolean(true) | Bson::Int32(1))
                });
                fields && inclusion && (p.spec.contains_key("_id") || covered(&"_id".into()))
            });
        let fetch = !filter.is_empty() || (!keys.is_empty() && (!sort_keys || !projection_keys));
        if !fetch && !keys.is_empty() {
            if let Some(project) = projection {
                if project.kind != "RETURN_KEY" {
                    project.kind = "PROJECTION_DEFAULT";
                }
            }
        }
        let fetch_late = fetch && filter.is_empty() && sort_keys;
        let sort_default = scored || !keys.is_empty() && filter.is_empty() && sort_keys;
        Ok(Access::TextOr(Box::new(Union {
            text,
            competition,
            predicate,
            branches,
            outer,
            subplan: filter.is_empty() && !native,
            filter,
            fetch_late,
            sort_default,
            fetch,
            native,
        })))
    }
}

impl Union {
    pub(super) fn cursor_access(
        &self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
    ) -> Result<()> {
        self.text.access(tx, ns.0);
        for branch in &self.branches {
            branch.source.cursor_access(tx, ns)?;
        }
        Ok(())
    }
    pub(super) fn visit(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        stats: &mut Stats,
        nested: bool,
        mut output: impl FnMut(Option<&mut DocumentTransaction<'_>>, Option<Value>) -> Result<bool>,
    ) -> Result<()> {
        let start = Instant::now();
        let mut seen = RecordSet::new();
        let mut branches = Vec::with_capacity(self.branches.len() + 1);
        let mut send = |storage: Option<&mut DocumentTransaction<'_>>,
                        doc: Document,
                        score: Option<f64>|
         -> Result<bool> {
            if !seen.insert(crate::ordered_key::encode(
                doc.get("_id").unwrap_or(&Bson::Null),
            )?)? {
                stats.duplicates += 1;
                return Ok(true);
            }
            stats.visited += 1;
            if !self.outer.matches(&doc)? {
                return Ok(true);
            }
            stats.matched += 1;
            output(
                storage,
                Some(Value::from_document(doc)?.with_text_score(score)),
            )
        };
        let mut first = Stats::default();
        self.text.visit(
            tx,
            ns,
            &self.predicate,
            &mut first,
            |storage, doc, score| send(Some(storage), doc, Some(score)),
        )?;
        let mut stopped = first.stopped;
        stats.docs = first.docs;
        stats.checks = first.matched;
        branches.push(first);
        for branch in &self.branches {
            let mut work = Stats::default();
            if stopped {
                work.stopped = true;
            } else {
                branch.source.visit_from(
                    tx,
                    ns,
                    &branch.query,
                    &mut work,
                    Delivery {
                        nested,
                        skip_keys: 0,
                    },
                    |storage, row| send(storage, row.expect("materialized text alternative"), None),
                )?;
                stopped = work.stopped;
            }
            if branch.fetched {
                stats.docs += work.docs;
                stats.checks += work.matched;
            }
            branches.push(work);
        }
        stats.stopped = stopped;
        stats.keys = branches.iter().map(|s| s.keys).sum();
        stats.seeks = branches.iter().map(|s| s.seeks).sum();
        stats.works = branches.iter().map(|s| s.works).sum();
        stats.branches = branches;
        stats.ms = start.elapsed().as_millis() as u64;
        Ok(())
    }

    pub(super) fn finish(&self, m: &mut Metrics) {
        if !self.fetch {
            return;
        }
        let stats = &mut m.read;
        let examined = if self.fetch_late {
            m.returned
        } else {
            stats.visited
        };
        if self.fetch_late {
            stats.checks = m.text_rows;
        }
        stats.docs += if self.native {
            examined.saturating_sub(stats.checks)
        } else {
            examined
        };
    }

    pub(super) fn render(
        &self,
        metrics: Option<&Metrics>,
        alternative: Option<Document>,
    ) -> Document {
        let empty = Metrics::default();
        let m = metrics.unwrap_or(&empty);
        let s = &m.read;
        let stats = metrics.map(|m| &m.read);
        let mut children = vec![self.text.render(metrics.is_some())];
        if let Some(child) = alternative {
            children.push(child);
        } else {
            for (i, branch) in self.branches.iter().enumerate() {
                let mut input = branch.source.render(s.branches.get(i + 1));
                if !branch.fetched && input.get_str("stage") == Ok("FETCH") {
                    let Bson::Document(child) = input.remove("inputStage").unwrap() else {
                        unreachable!()
                    };
                    input = child;
                }
                children.push(input);
            }
        }
        let mut union = stage(
            "OR",
            &Document::new(),
            stats,
            s.works,
            s.visited,
            !s.stopped,
        );
        if metrics.is_some() {
            union.insert("dupsTested", number(s.visited + s.duplicates));
            union.insert("dupsDropped", number(s.duplicates));
        }
        union.insert("inputStages", children);
        if !self.fetch {
            return union;
        }
        let count = if self.fetch_late {
            m.returned
        } else {
            s.matched
        };
        let mut fetch = stage("FETCH", &self.filter, stats, s.works, count, !s.stopped);
        if metrics.is_some() {
            fetch.insert(
                "docsExamined",
                number(if self.fetch_late { count } else { s.visited }),
            );
            fetch.insert("alreadyHasObj", number(s.checks));
        }
        fetch.insert("inputStage", union);
        fetch
    }
}
