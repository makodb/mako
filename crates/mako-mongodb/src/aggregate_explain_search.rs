//! Find plans for searches whose index supplies its own result order.
//! Share projection movement and outer sort, skip and limit handling.
use super::*;
use crate::{
    secondary_scan::{needs_score, Index},
    text_search::Scan,
};

pub(crate) struct SearchFind {
    pub index: Index,
    pub text: Option<Box<Scan>>,
    pub query: Query,
    pub projection: Projection,
    pub allow_disk: bool,
    pub return_key: bool,
    pub skip: u64,
    pub limit: Option<u64>,
}

impl SearchFind {
    pub(crate) fn explain(
        mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        request: &Request,
    ) -> Result<Document> {
        let started = Instant::now();
        let record_id = doc! {"$recordId":{"$meta":"recordId"}};
        let fields = request
            .command
            .get_document("projection")
            .ok()
            .filter(|d| !d.is_empty())
            .or_else(|| {
                (request.command.get_bool("showRecordId") == Ok(true)).then_some(&record_id)
            });
        let pattern = request
            .command
            .get_document("sort")
            .ok()
            .filter(|d| !d.is_empty());
        let scored = fields.is_some_and(|d| d.values().any(needs_score))
            || pattern.is_some_and(|d| d.values().any(needs_score));
        let sort = if let Some(pattern) = pattern {
            let context = Context::default()
                .with_text_score(self.text.is_some())
                .with_proximity(self.text.is_none());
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
        let access = if let Some(text) = self.text {
            text_or::TextSource {
                index: self.index,
                scan: *text,
                scored,
                native: false,
                deadline: request.deadline,
            }
            .access(&mut self.query, &mut projection, sort.as_deref(), false)?
        } else {
            let top = self
                .limit
                .filter(|_| sort.is_none())
                .and_then(|n| n.checked_add(self.skip));
            Access::Geo(Box::new(crate::geo::near::Proximity::new(
                self.index,
                &self.query,
                None,
                self.allow_disk,
                top,
            )?))
        };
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

/// A count consumes matches without projecting any fields. Distinct
/// requires a fetched plan but does not materialize the distinct set in
/// explain. Write stages need the matched BSON for their private images.
pub(crate) enum SearchConsumer<'a> {
    Count {
        top: Option<u64>,
    },
    Distinct,
    Write {
        single: bool,
        sort: Option<&'a crate::sort::Sort>,
    },
}

pub(crate) struct SearchRead {
    plan: Plan,
    metrics: Metrics,
    documents: bool,
}

impl SearchConsumer<'_> {
    pub(crate) fn prepare(
        self,
        tx: &mut DocumentTransaction<'_>,
        (db, name): (&str, &str),
        query: &mut Query,
        policy: &crate::plan_cache::filters::Policy,
        hint: &Hint,
        strict: bool,
    ) -> Result<Source> {
        let sort = match self {
            Self::Write { sort, .. } => sort,
            _ => None,
        };
        let natural_sort = sort.is_some_and(|s| s.natural_reverse.is_some());
        let scored = sort.is_some_and(crate::sort::Sort::has_text_score);
        // Ordering belongs inside SUBPLAN. A mixed text disjunction
        // can sort on covered keys before fetching the winning image.
        let sorting = if let Some(pattern) = sort.filter(|_| !natural_sort) {
            let context = Context::default()
                .with_text_score(query.text().is_some())
                .with_proximity(query.near().is_some());
            let mut sorting = Sorting::parse_stage(
                &Bson::Document(pattern.explain_pattern()),
                false,
                Some(&context),
            )?;
            sorting.top = matches!(self, Self::Write { single: true, .. }).then_some(1);
            Some(Box::new(sorting))
        } else {
            None
        };
        let access = if query.text().is_some() {
            let options = crate::text_search::Options {
                strict,
                hinted: hint.explicit(),
                natural_sort,
                ..Default::default()
            };
            let (index, scan) = tx.text_index(db, name, query, policy, options)?;
            query.prepare_expression_constants(true);
            text_or::TextSource {
                index,
                scan,
                scored,
                native: false,
                deadline: None,
            }
            .access(
                query,
                &mut None,
                sorting.as_deref(),
                matches!(self, Self::Count { .. }),
            )?
        } else {
            if natural_sort {
                return Err(Error::bad_value(
                    "geoNear expression not allowed with $natural sort order",
                ));
            }
            let Some(index) = tx.proximity_index(db, name, query, hint, strict, policy)? else {
                return Ok(Source::eof());
            };
            let top = match self {
                Self::Count { top } => top,
                Self::Write {
                    single: true,
                    sort: None,
                } => Some(1),
                _ => None,
            };
            Access::Geo(Box::new(crate::geo::near::Proximity::new(
                index, query, None, false, top,
            )?))
        };
        let plan = Plan {
            access,
            source: Source::eof(),
            query: query.clone(),
            projection: None,
            skip: 0,
            skip_keys: 0,
            limit: None,
            sort: sorting,
            sort_from_keys: false,
        };
        Ok(Source::search(SearchRead {
            plan,
            metrics: Metrics::default(),
            documents: matches!(self, Self::Write { .. }),
        }))
    }
}

impl SearchRead {
    pub(crate) fn render(&self, execution: bool) -> Document {
        let mut child =
            self.plan
                .render_tree(execution.then_some(&self.metrics), None, self.documents);
        child.remove("isCached");
        child
    }

    pub(crate) fn visit(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        stats: &mut Stats,
        mut output: impl FnMut(Option<Document>) -> Result<bool>,
    ) -> Result<()> {
        let result = self.plan.run(tx, ns, &mut self.metrics, false, |_, row| {
            if !self.documents {
                return output(None);
            }
            let row = row.expect("search returns a document");
            let Bson::Document(doc) = row.materialize(crate::insert::MAX_STORED_BYTES)? else {
                unreachable!("write search returns a document")
            };
            output(Some(doc))
        });
        *stats = self.metrics.read.clone();
        result
    }
}
