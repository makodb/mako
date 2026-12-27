//! Resume after the distinct component, before any following compound
//! fields, record positions or incarnation bytes. Each seek visits at most
//! one entry, including an entry that crossed the last requested interval.
use crate::{
    error::{Error, Result},
    index_bounds::{Bounds, Endpoint},
    secondary_bounds::{self, Check, Plan},
    secondary_scan::Index,
    storage::{DocumentTransaction, RecordRef},
};

pub(crate) struct Secondary {
    plan: Plan,
    field: usize,
    reverse: bool,
    position: Option<Vec<u8>>,
    pub keys: u64,
}

impl Secondary {
    pub fn new(plan: Plan, field: usize, reverse: bool) -> Self {
        let position = plan.step_start(reverse);
        Self {
            plan,
            field,
            position,
            reverse,
            keys: 0,
        }
    }

    pub fn next(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        index: &Index,
    ) -> Result<Option<(Vec<u8>, RecordRef)>> {
        while let Some(start) = self.position.take() {
            crate::session_cache::check_interrupt()?;
            let bounds = if self.reverse {
                Bounds::range(Endpoint::new(vec![0], true), Endpoint::new(start, false))
            } else {
                Bounds::range(Endpoint::new(start, true), Endpoint::new(vec![255], false))
            };
            let Some((key, record)) =
                tx.first_secondary_entry(index, &bounds, None, self.reverse)?
            else {
                break;
            };
            self.keys += 1;
            match self.plan.step_check(&key, self.reverse)? {
                Check::Done => break,
                Check::Seek(next) => {
                    if if self.reverse {
                        next > key
                    } else {
                        next <= key
                    } {
                        return Err(Error::new(
                            1,
                            "InternalError",
                            "distinct index seek did not advance",
                        ));
                    }
                    self.position = Some(next);
                }
                Check::Valid => {
                    let mut end = 0;
                    for component in &self.plan.components[..=self.field] {
                        end +=
                            crate::ordered_key::component_len(&key[end..], component.descending)?;
                    }
                    // Reverse bounds are exclusive. The component prefix
                    // itself is strictly below every record in its class.
                    self.position = Some(if self.reverse {
                        key[..end].to_vec()
                    } else {
                        secondary_bounds::successor(&key[..end])
                    });
                    return Ok(Some((key, record)));
                }
            }
        }
        Ok(None)
    }
}

pub(crate) enum Cursor {
    Identifier {
        scan: crate::index_scan::Scan,
        reverse: bool,
    },
    Secondary {
        scan: Secondary,
        index: Box<Index>,
    },
}

impl Cursor {
    pub(crate) fn fields(&self, query: &crate::query::Query) -> Result<bson::Document> {
        use crate::explain::read::index_fields;
        let (mut fields, reverse) = match self {
            Self::Identifier { reverse, .. } => {
                let source =
                    query.explain_identifier_plan(query.identifier_bounds()?.as_ref(), *reverse)?;
                let intervals = source
                    .get_document("inputStage")
                    .unwrap()
                    .get_document("indexBounds")
                    .unwrap()
                    .clone();
                (
                    index_fields(&crate::collation::identifier_spec(), None, false, intervals)?,
                    *reverse,
                )
            }
            Self::Secondary { scan, index } => {
                let bounds = query.explain_secondary_bounds(&scan.plan, scan.reverse)?;
                (
                    index_fields(&index.spec, Some(index), false, bounds)?,
                    scan.reverse,
                )
            }
        };
        if reverse {
            fields.insert("direction", "backward");
        }
        Ok(fields)
    }

    pub fn identifier(bounds: Bounds, reverse: bool) -> Self {
        Self::Identifier {
            scan: crate::index_scan::Scan::distinct(bounds),
            reverse,
        }
    }

    pub fn secondary(index: Box<Index>, plan: Plan, field: usize, reverse: bool) -> Self {
        Self::Secondary {
            scan: Secondary::new(plan, field, reverse),
            index,
        }
    }

    pub fn access(&self, tx: &mut DocumentTransaction<'_>, (db, name): (&str, &str)) -> Result<()> {
        match self {
            Self::Identifier { .. } => tx.identifier_access(db, name),
            Self::Secondary { index, .. } => {
                tx.index_access(db, index.id);
                Ok(())
            }
        }
    }

    pub fn next(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
    ) -> Result<Option<RecordRef>> {
        use crate::index_scan::Step;
        match self {
            Self::Identifier { scan, reverse } => loop {
                match scan.work(tx, ns.0, ns.1, *reverse)? {
                    Step::Advanced((_, record)) => return Ok(Some(record)),
                    Step::NeedTime => (),
                    Step::Eof => return Ok(None),
                }
            },
            Self::Secondary { index, scan } => Ok(scan.next(tx, index)?.map(|(_, record)| record)),
        }
    }

    pub fn keys(&self) -> u64 {
        match self {
            Self::Identifier { scan, .. } => scan.keys_examined as u64,
            Self::Secondary { scan, .. } => scan.keys,
        }
    }
}

type Output<'a> = dyn FnMut(&mut DocumentTransaction<'_>, bson::Document) -> Result<bool> + 'a;

pub(crate) struct Distinct {
    pub transform: Option<bson::Document>,
    pub fields: bson::Document,
    pub scan: Cursor,
    pub fetch: bool,
}

impl Distinct {
    pub fn render(&self, stats: Option<&crate::explain::read::Stats>) -> bson::Document {
        use crate::explain::read::{number, stage, Stats};
        use bson::{doc, Document};
        let empty = Stats::default();
        let s = stats.unwrap_or(&empty);
        let node = |kind| {
            stage(
                kind,
                &Document::new(),
                stats,
                s.works,
                s.matched,
                !s.stopped,
            )
        };
        let mut child = node("DISTINCT_SCAN");
        child.extend(self.fields.clone());
        if stats.is_some() {
            child.insert("keysExamined", number(s.keys));
        }
        if self.fetch {
            let mut fetch = node("FETCH");
            if stats.is_some() {
                fetch.extend(doc! {"docsExamined":number(s.docs),"alreadyHasObj":0});
            }
            fetch.insert("inputStage", child);
            child = fetch;
        }
        if let Some(transform) = &self.transform {
            let mut projection = node(if self.fetch {
                "PROJECTION_SIMPLE"
            } else {
                "PROJECTION_COVERED"
            });
            projection.insert("transformBy", transform);
            projection.insert("inputStage", child);
            child = projection;
        }
        child
    }

    pub fn run(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: (&str, &str),
        stats: &mut crate::explain::read::Stats,
        mut output: Option<&mut Output<'_>>,
    ) -> Result<()> {
        while let Some(record) = self.scan.next(tx, ns)? {
            // Mako's ordered keys preserve comparison order but not the
            // BSON representation. Materialize from the record when a
            // downstream operation needs the original value.
            if self.fetch || output.is_some() {
                let Some(document) = tx.fetch_reference(&record)? else {
                    continue;
                };
                if let Some(send) = &mut output {
                    stats.stopped = !send(tx, document)?;
                }
                stats.docs += u64::from(self.fetch);
            }
            stats.matched += 1;
            if stats.stopped {
                break;
            }
        }
        stats.keys = self.scan.keys();
        stats.works = stats.keys + u64::from(!stats.stopped);
        Ok(())
    }
}
