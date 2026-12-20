//! QueryPlanner describes the selected geo index. Execution adds the
//! individual FETCH and IXSCAN pairs opened as the search radius grows.
use super::{scan, Units};
use crate::{
    error::{Error, Result},
    explain::read::{index_fields, index_stage, number, stage, Stats},
    expression_value::Value,
    geo::{index::Kind, stage::Source},
    query::Query,
    secondary_scan::Index,
    storage::DocumentTransaction,
};
use bson::{doc, Document};
use std::time::Instant;

pub(crate) struct Proximity {
    index: Index,
    source: Option<Box<Source>>,
    allow_disk: bool,
    top: Option<usize>,
    residual: Query,
    filter: Document,
    key_filter: Document,
    annulus: Document,
    plane: bool,
    ranges: Vec<(Document, Stats, scan::Interval)>,
    unit_scale: f64,
}

impl Proximity {
    pub(crate) fn new(
        index: Index,
        query: &Query,
        source: Option<Box<Source>>,
        allow_disk: bool,
        top: Option<u64>,
    ) -> Result<Self> {
        let plane = matches!(Kind::parse(&index.spec)?, Some(Kind::Plane(_)));
        let (_, near) = query.near().expect("planned near predicate");
        let annulus = if plane && matches!(near.units, Units::Planar) {
            doc! {"$TwoDPtInAnnulusExpression":true}
        } else {
            Document::new()
        };
        let (_, covered, residual) = query.proximity_constraints(&index)?;
        let key_filter = if plane && !covered.match_all() {
            covered.explain_ordered_filter()?
        } else {
            Document::new()
        };
        let mut ordered = residual.clone();
        ordered.order_secondary_explain_filter(Some(&[]));
        let filter = ordered.explain_ordered_filter()?;
        // A residual filter can reject arbitrarily many nearby documents.
        let top = top.and_then(|n| usize::try_from(n).ok());
        Ok(Self {
            unit_scale: if matches!(near.units, Units::Radians(_)) {
                super::EARTH_RADIUS
            } else {
                1.0
            },
            index,
            source,
            allow_disk,
            top,
            residual,
            filter,
            key_filter,
            annulus,
            plane,
            ranges: Vec::new(),
        })
    }

    pub(crate) fn access(&self, tx: &mut DocumentTransaction<'_>, db: &str) {
        tx.index_access(db, self.index.id);
    }

    pub(crate) fn visit(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        query: &Query,
        stats: &mut Stats,
        mut output: impl FnMut(Option<&mut DocumentTransaction<'_>>, Option<Value>) -> Result<bool>,
    ) -> Result<()> {
        let start = Instant::now();
        let mut waves = Vec::new();
        let rows = scan::measured(
            tx,
            &self.index,
            query,
            self.allow_disk,
            self.top,
            &mut waves,
        );
        for (plan, work, interval) in waves {
            stats.keys += work.keys;
            stats.docs += work.docs;
            stats.seeks += work.seeks;
            stats.works += work.works;
            let bounds = query.explain_secondary_bounds(&plan, false)?;
            let mut fields = index_fields(&self.index.spec, Some(&self.index), false, bounds)?;
            if self.plane {
                fields.remove("multiKeyPaths");
                if !self.key_filter.is_empty() {
                    fields.insert("filter", self.key_filter.clone());
                }
            }
            self.ranges.push((fields, work, interval));
        }
        let mut rows = rows?;
        let (path, near) = query.near().unwrap();
        while let Some(document) = rows.next()? {
            crate::session_cache::check_interrupt()?;
            stats.visited += 1;
            let hit = near.closest(&document, path)?.ok_or_else(|| {
                Error::new(
                    1,
                    "InternalError",
                    "proximity result has no matching location",
                )
            })?;
            let distance = hit.distance;
            let meters = distance * self.unit_scale;

            let pos = self.ranges.partition_point(|(_, _, interval)| {
                interval.upper < meters || !interval.inclusive && interval.upper == meters
            });
            let last = self.ranges.len().saturating_sub(1);
            if let Some((_, _, interval)) = self.ranges.get_mut(pos.min(last)) {
                interval.returned += 1;
            }
            if !self.filter.is_empty() {
                stats.docs += 1;
                if !self.residual.matches(&document)? {
                    continue;
                }
            }
            let row = if let Some(source) = &self.source {
                source.decorate(document)?
            } else {
                let location = Value::from_bson(hit.location.clone())?;
                Value::from_document(document)?.with_proximity(distance, location)
            };
            stats.matched += 1;
            if !output(Some(tx), Some(row))? {
                stats.stopped = true;
                break;
            }
        }
        stats.works += stats.visited + u64::from(!stats.stopped);
        stats.ms = start.elapsed().as_millis() as u64;
        Ok(())
    }

    pub(crate) fn render(&self, stats: Option<&Stats>) -> Document {
        let empty = Stats::default();
        let s = stats.unwrap_or(&empty);
        let kind = if self.plane {
            "GEO_NEAR_2D"
        } else {
            "GEO_NEAR_2DSPHERE"
        };
        let mut root = stage(
            kind,
            &Document::new(),
            stats,
            s.works,
            s.visited,
            !s.stopped,
        );
        root.extend(doc! {
            "keyPattern":self.index.spec.get_document("key").unwrap(),
            "indexName":self.index.spec.get_str("name").unwrap(),
            "indexVersion":self.index.spec.get_i32("v").unwrap_or(2)
        });
        if stats.is_some() {
            let intervals: Vec<_> = self
                .ranges
                .iter()
                .map(|(_, _, r)| {
                    doc! {
                        "minDistance": r.lower,
                        "maxDistance": r.upper,
                        "maxInclusive": r.inclusive,
                        "nBuffered":number(r.buffered),
                        "nReturned":number(r.returned),
                    }
                })
                .collect();
            root.insert("searchIntervals", intervals);
        }
        let mut children: Vec<_> = self
            .ranges
            .iter()
            .map(|(fields, work, _)| {
                index_stage(fields, false, Some(&self.annulus), stats.map(|_| work))
            })
            .collect();
        if children.len() == 1 {
            root.insert("inputStage", children.pop().unwrap());
        } else if !children.is_empty() {
            root.insert("inputStages", children);
        }
        if self.filter.is_empty() {
            return root;
        }
        let mut fetch = stage("FETCH", &self.filter, stats, s.works, s.matched, !s.stopped);
        if stats.is_some() {
            fetch.extend(doc! {"docsExamined":number(s.visited),"alreadyHasObj":number(s.visited)});
        }
        fetch.insert("inputStage", root);
        fetch
    }
}
