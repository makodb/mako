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

pub(super) struct Secondary<'a> {
    plan: &'a Plan,
    field: usize,
    position: Option<Vec<u8>>,
    pub keys: u64,
}

impl<'a> Secondary<'a> {
    pub fn new(plan: &'a Plan, field: usize) -> Self {
        Self {
            plan,
            field,
            position: plan.step_start(false),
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
            let bounds = Bounds::range(Endpoint::new(start, true), Endpoint::new(vec![255], false));
            let Some((key, record)) = tx.first_secondary_entry(index, &bounds, None, false)? else {
                break;
            };
            self.keys += 1;
            match self.plan.step_check(&key, false)? {
                Check::Done => break,
                Check::Seek(next) => {
                    if next <= key {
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
                    self.position = Some(secondary_bounds::successor(&key[..end]));
                    return Ok(Some((key, record)));
                }
            }
        }
        Ok(None)
    }
}

/// Identifier keys are unique, so a strict lower bound on the previous
/// key reaches the next class. Check the upper bound after reading the key.
pub(super) fn identifiers(
    tx: &mut DocumentTransaction<'_>,
    (db, name): (&str, &str),
    bounds: &Bounds,
    stats: &mut crate::explain::read::Stats,
    fetch: bool,
) -> Result<()> {
    let Some(first) = bounds.intervals.first() else {
        return Ok(());
    };
    let mut current = first.lower.clone();
    let mut pos = 0;
    while pos < bounds.intervals.len() {
        crate::session_cache::check_interrupt()?;
        stats.works += 1;
        let span = Bounds::range(current.clone(), Endpoint::new(vec![129], true));
        let Some((key, record)) = tx.first_identifier_reference(db, name, &span, None, false)?
        else {
            break;
        };
        stats.keys += 1;
        while let Some(interval) = bounds.intervals.get(pos) {
            let upper = &interval.upper;
            if key.as_slice() > upper.key.as_ref()
                || (key.as_slice() == upper.key.as_ref() && !upper.inclusive)
            {
                pos += 1;
                continue;
            }
            let lower = &interval.lower;
            if key.as_slice() < lower.key.as_ref()
                || (key.as_slice() == lower.key.as_ref() && !lower.inclusive)
            {
                current = lower.clone();
            } else {
                if fetch {
                    tx.fetch_reference(&record)?;
                    stats.docs += 1;
                }
                stats.matched += 1;
                current = Endpoint::new(key, false);
            }
            break;
        }
    }
    Ok(())
}
