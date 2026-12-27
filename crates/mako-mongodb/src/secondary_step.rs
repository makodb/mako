//! A secondary IXSCAN work step: one entry, a gap seek, deduplication, or EOF.
use crate::{
    error::Result,
    index_bounds::{Bounds, Endpoint},
    index_scan::Step,
    merge_slots::Slots,
    record_set::RecordSet,
    secondary_bounds::{Check, Plan},
    secondary_scan::Index,
    storage::{DocumentTransaction, RecordRef},
};

#[derive(Default)]
pub(crate) struct Stats {
    pub keys: usize,
    pub seeks: usize,
    pub duplicate_checks: usize,
    pub duplicates: usize,
}

pub(crate) struct Scan {
    pub plan: Plan,
    pub stats: Stats,
    reverse: bool,
    slot: usize,
    simple: bool,
    started: bool,
    seek: bool,
    exhausted: bool,
    seen: Option<RecordSet>,
}

impl Scan {
    pub fn new(plan: Plan, reverse: bool, dedup: bool, slot: usize) -> Self {
        Self {
            simple: plan.step_single(),
            plan,
            stats: Stats::default(),
            reverse,
            slot,
            started: false,
            seek: true,
            exhausted: false,
            seen: dedup.then(RecordSet::new),
        }
    }

    pub fn restart(&self) -> Self {
        self.restart_at(0)
    }

    pub fn restart_at(&self, slot: usize) -> Self {
        Self::new(self.plan.clone(), self.reverse, self.seen.is_some(), slot)
    }

    pub fn set_dedup_before_start(&mut self, dedup: bool) {
        assert!(!self.started);
        self.seen = dedup.then(RecordSet::new);
    }

    pub fn reversed(&self) -> bool {
        self.reverse
    }

    pub fn exhausted(&self) -> bool {
        self.exhausted
    }

    fn finish(&mut self, slots: &mut Slots) -> Step<(Vec<u8>, RecordRef)> {
        self.exhausted = true;
        slots.remove(self.slot);
        Step::Eof
    }

    pub fn work(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        index: &Index,
        slots: &mut Slots,
    ) -> Result<Step<(Vec<u8>, RecordRef)>> {
        crate::session_cache::check_interrupt()?;
        if self.exhausted {
            return Ok(Step::Eof);
        }
        let position = if self.started {
            slots.get(self.slot)?
        } else {
            let Some(start) = self.plan.step_start(self.reverse) else {
                return Ok(self.finish(slots));
            };
            Some(start)
        };
        let bounds = if self.simple {
            Bounds::range(
                Endpoint::new(self.plan.step_start(false).expect("nonempty bounds"), true),
                Endpoint::new(self.plan.step_start(true).expect("nonempty bounds"), false),
            )
        } else if self.seek {
            let start = position.as_ref().expect("seek position").clone();
            if self.reverse {
                Bounds::range(Endpoint::new(vec![0], true), Endpoint::new(start, false))
            } else {
                Bounds::range(Endpoint::new(start, true), Endpoint::new(vec![255], false))
            }
        } else {
            Bounds::range(
                Endpoint::new(vec![0], true),
                Endpoint::new(vec![255], false),
            )
        };
        let after = if self.seek { None } else { position.as_deref() };
        self.stats.seeks += usize::from(self.seek);
        self.started = true;
        let Some((key, record)) = tx.first_secondary_entry(index, &bounds, after, self.reverse)?
        else {
            return Ok(self.finish(slots));
        };
        self.stats.keys += 1;
        if !self.simple {
            match self.plan.step_check(&key, self.reverse)? {
                Check::Valid => (),
                Check::Seek(next) => {
                    slots.set(self.slot, next)?;
                    self.seek = true;
                    return Ok(Step::NeedTime);
                }
                Check::Done => return Ok(self.finish(slots)),
            }
        }
        self.seek = false;
        slots.set(self.slot, key.clone())?;
        if let Some(seen) = &mut self.seen {
            self.stats.duplicate_checks += 1;
            if !seen.insert(key[key.len() - 12..].to_vec())? {
                self.stats.duplicates += 1;
                return Ok(Step::NeedTime);
            }
        }
        Ok(Step::Advanced((key, record)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{query::Query, storage::Store};
    use bson::{doc, Bson};

    #[test]
    fn secondary_work_steps_match_pinned_reference() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let mut previous = None;
        for (number, line) in include_str!("../tests/fixtures/secondary_work.hex")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let bytes: Vec<_> = (0..line.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&line[i..i + 2], 16).unwrap())
                .collect();
            let case = crate::codec::decode(&bytes).unwrap();
            let group = case.get_i32("group").unwrap();
            let collection = format!("group{group}");
            if previous != Some(group) {
                for document in case.get_array("documents").unwrap() {
                    store
                        .transaction(&mut worker, |tx| {
                            tx.insert(
                                "secondary_work",
                                &collection,
                                document.as_document().unwrap(),
                            )
                        })
                        .unwrap();
                }
                let definition = crate::index_spec::normalize(
                    &doc! {"key":case.get_document("pattern").unwrap().clone(),"name":"candidate"},
                )
                .unwrap();
                store
                    .create_indexes(&mut worker, "secondary_work", &collection, &[definition])
                    .unwrap();
                previous = Some(group);
            }
            let query = Query::parse(case.get_document("query").unwrap()).unwrap();
            store
                .transaction(&mut worker, |tx| {
                    let index = tx
                        .resolve_secondary_hint(
                            "secondary_work",
                            &collection,
                            &Bson::String("candidate".into()),
                            false,
                        )?
                        .unwrap();
                    let plan = Plan::new(&index, &query)?;
                    let dedup = index
                        .paths
                        .as_ref()
                        .is_none_or(|paths| paths.iter().any(|path| !path.is_empty()));
                    let mut scan = Scan::new(plan, case.get_bool("reverse").unwrap(), dedup, 0);
                    let mut slots = Slots::new(1);
                    let (mut ids, mut positions) = (Vec::<Bson>::new(), Vec::<Bson>::new());
                    let mut works = 0i32;
                    loop {
                        works += 1;
                        assert!(works < 1000, "case {number}: {case:?}");
                        match scan.work(tx, &index, &mut slots)? {
                            Step::Advanced((key, record)) => {
                                if let Some(document) =
                                    tx.fetch_secondary_reference(&index, &key, &record)?
                                {
                                    if query.matches(&document)? {
                                        ids.push(document.get("_id").unwrap().clone());
                                        positions.push(works.into());
                                    }
                                }
                            }
                            Step::NeedTime => (),
                            Step::Eof => break,
                        }
                    }
                    assert_eq!(
                        &ids,
                        case.get_array("ids").unwrap(),
                        "rows in case {number}"
                    );
                    assert_eq!(
                        &positions,
                        case.get_array("positions").unwrap(),
                        "steps in case {number}"
                    );
                    assert_eq!(
                        works,
                        case.get_i32("works").unwrap(),
                        "work count in case {number}"
                    );
                    assert_eq!(
                        scan.stats.keys as i32,
                        case.get_i32("keys").unwrap(),
                        "keys in case {number}"
                    );
                    assert_eq!(
                        scan.stats.seeks as i32,
                        case.get_i32("seeks").unwrap(),
                        "seeks in case {number}"
                    );
                    assert_eq!(
                        scan.stats.duplicates as i32,
                        case.get_i32("duplicates").unwrap(),
                        "duplicates in case {number}"
                    );
                    Ok(())
                })
                .unwrap();
        }
    }
}
