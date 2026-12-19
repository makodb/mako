//! One-step identifier scans, including interval-gap seeks and terminal EOF.
use crate::{
    error::Result,
    index_bounds::Bounds,
    storage::{DocumentTransaction, RecordRef},
};

pub(crate) enum Step<T> {
    Advanced(T),
    NeedTime,
    Eof,
}

pub(crate) struct Scan {
    pub keys_examined: usize,
    pub seeks: usize,
    bounds: Bounds,
    after: Option<Vec<u8>>,
    interval: usize,
    seek: bool,
    exhausted: bool,
    check_end: bool,
}

impl Scan {
    pub fn new(bounds: Bounds) -> Self {
        Self {
            keys_examined: 0,
            seeks: 0,
            bounds,
            after: None,
            interval: 0,
            seek: true,
            exhausted: false,
            check_end: false,
        }
    }

    // A clustered scan observes every record between the outer bounds
    // (the query rechecks gaps), including the first read past the end.
    pub fn clustered(mut bounds: Bounds) -> Self {
        if bounds.intervals.len() > 1 {
            let last = bounds.intervals.pop().unwrap();
            bounds.intervals[0].upper = last.upper;
            bounds.intervals.truncate(1);
        }
        Self::distinct(bounds)
    }

    // A DISTINCT_SCAN checks the first physical key past a requested
    // interval too, but keeps disjoint intervals for the next seek.
    pub fn distinct(bounds: Bounds) -> Self {
        Self {
            check_end: true,
            ..Self::new(bounds)
        }
    }

    pub fn exhausted(&self) -> bool {
        self.exhausted
    }

    pub fn work(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        reverse: bool,
    ) -> Result<Step<(Vec<u8>, RecordRef)>> {
        crate::session_cache::check_interrupt()?;
        self.seeks += usize::from(self.seek && !self.exhausted);
        if self.exhausted || self.bounds.intervals.is_empty() {
            self.exhausted = true;
            return Ok(Step::Eof);
        }
        // A single _id index lookup uses an end position. Otherwise inspect
        // the next physical key. A gap costs a step before seeking.
        let check_end = self.check_end || self.bounds.intervals.len() > 1;
        let range = if check_end {
            let all = Bounds::all();
            Some(if self.seek {
                let interval = &self.bounds.intervals[self.index(reverse)];
                if reverse {
                    Bounds::range(all.intervals[0].lower.clone(), interval.upper.clone())
                } else {
                    Bounds::range(interval.lower.clone(), all.intervals[0].upper.clone())
                }
            } else {
                all
            })
        } else {
            None
        };
        let after = if self.seek {
            None
        } else {
            self.after.as_deref()
        };
        let Some((key, record)) = tx.first_identifier_reference(
            database,
            collection,
            range.as_ref().unwrap_or(&self.bounds),
            after,
            reverse,
        )?
        else {
            self.exhausted = true;
            return Ok(Step::Eof);
        };
        self.seek = false;
        self.keys_examined += 1;
        self.after = Some(key.clone());
        if check_end {
            loop {
                let interval = &self.bounds.intervals[self.index(reverse)];
                let passed = if reverse {
                    key.as_slice() < interval.lower.key.as_ref()
                        || key.as_slice() == interval.lower.key.as_ref()
                            && !interval.lower.inclusive
                } else {
                    key.as_slice() > interval.upper.key.as_ref()
                        || key.as_slice() == interval.upper.key.as_ref()
                            && !interval.upper.inclusive
                };
                if passed {
                    self.interval += 1;
                    if self.interval == self.bounds.intervals.len() {
                        self.exhausted = true;
                        return Ok(Step::Eof);
                    }
                    continue;
                }
                let before = if reverse {
                    key.as_slice() > interval.upper.key.as_ref()
                        || key.as_slice() == interval.upper.key.as_ref()
                            && !interval.upper.inclusive
                } else {
                    key.as_slice() < interval.lower.key.as_ref()
                        || key.as_slice() == interval.lower.key.as_ref()
                            && !interval.lower.inclusive
                };
                if before {
                    self.seek = true;
                    return Ok(Step::NeedTime);
                }
                break;
            }
        }
        Ok(Step::Advanced((key, record)))
    }

    fn index(&self, reverse: bool) -> usize {
        if reverse {
            self.bounds.intervals.len() - self.interval - 1
        } else {
            self.interval
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{query::Query, storage::Store};
    use bson::doc;

    #[test]
    fn work_counts_and_rows_match_pinned_reference_across_interval_gaps() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let samples = [
            vec![],
            vec![0],
            vec![1],
            vec![1, 3],
            vec![1, 2, 3],
            vec![0, 2, 4, 6],
            (0..9).collect(),
            vec![2, 4, 6],
        ];
        let queries = [
            doc! {"_id": {"$in": [1, 3]}},
            doc! {"_id": {"$in": [1, 3, 5]}},
            doc! {"_id": {"$gte": 1, "$lt": 3}},
            doc! {"_id": {"$ne": 3}},
            doc! {"$or": [{"_id": {"$lt": 2}}, {"_id": {"$gte": 4}}]},
            doc! {"_id": {"$in": []}},
        ];
        for (sample, identifiers) in samples.iter().enumerate() {
            store
                .transaction(&mut worker, |tx| {
                    let collection = sample.to_string();
                    tx.create_collection("steps", &collection)?;
                    for id in identifiers {
                        tx.insert("steps", &collection, &doc! {"_id": *id})?;
                    }
                    Ok(())
                })
                .unwrap();
        }
        let mut cases = 0;
        for line in include_str!("../tests/fixtures/index_work.tsv")
            .lines()
            .filter(|line| !line.starts_with('#') && !line.is_empty())
        {
            let fields: Vec<_> = line.split('\t').collect();
            let query: usize = fields[1].parse().unwrap();
            let reverse = fields[2] == "-1";
            let expected_works: usize = fields[3].parse().unwrap();
            let expected_waits: usize = fields[4].parse().unwrap();
            let expected: Vec<i32> = fields[5]
                .split(',')
                .filter(|value| *value != "-")
                .map(|value| value.parse().unwrap())
                .collect();
            let bounds = Query::parse(&queries[query])
                .unwrap()
                .identifier_bounds()
                .unwrap()
                .unwrap();
            let mut scan = Scan::new(bounds);
            let mut works = 0;
            let mut waits = 0;
            let mut actual = Vec::new();
            let mut positions = Vec::new();
            loop {
                works += 1;
                assert!(works < 100, "nonterminating scan: {line}");
                let step = store
                    .transaction(&mut worker, |tx| {
                        match scan.work(tx, "steps", fields[0], reverse)? {
                            Step::Advanced((_, record)) => Ok(Step::Advanced(
                                tx.fetch_reference(&record)?
                                    .unwrap()
                                    .get_i32("_id")
                                    .unwrap(),
                            )),
                            Step::NeedTime => Ok(Step::NeedTime),
                            Step::Eof => Ok(Step::Eof),
                        }
                    })
                    .unwrap();
                match step {
                    Step::Advanced(id) => {
                        actual.push(id);
                        positions.push(works);
                    }
                    Step::NeedTime => waits += 1,
                    Step::Eof => break,
                }
            }
            assert_eq!(
                (works, waits, actual),
                (expected_works, expected_waits, expected),
                "{line}"
            );
            let expected_positions: Vec<usize> = fields[6]
                .split(',')
                .filter(|value| *value != "-")
                .map(|value| value.parse().unwrap())
                .collect();
            assert_eq!(positions, expected_positions, "{line}");
            assert!(scan.exhausted());
            cases += 1;
        }
        assert_eq!(cases, 96);
    }
}
