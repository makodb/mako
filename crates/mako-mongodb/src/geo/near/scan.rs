//! Scan neighboring geographic cells with one record per document in each
//! interval. A multikey record keeps its closest distance across intervals.
use crate::error::Result;
use crate::explain::read::Stats;
use crate::index_scan::Step;
use crate::merge_slots::Slots;
use crate::query::Query;
use crate::record_set::RecordSet;
use crate::secondary_bounds::Plan;
use crate::secondary_scan::Index;
use crate::secondary_step::Scan;
use crate::sort::{Sorted, Sorter};
use crate::storage::{DocumentTransaction, RecordRef};
use bson::Document;

struct Candidate {
    record: RecordRef,
    document: Document,
    distance: f64,
    lower: f64,
}

pub(super) struct Interval {
    pub lower: f64,
    pub upper: f64,
    pub inclusive: bool,
    pub buffered: u64,
    pub returned: u64,
}

pub(super) type Measurements = Vec<(Plan, Stats, Interval)>;

fn scan<T>(
    tx: &mut DocumentTransaction<'_>,
    index: &Index,
    query: &Query,
    target: &mut T,
    mut profile: Option<&mut Measurements>,
    mut push: impl FnMut(&mut T, Candidate) -> Result<bool>,
    progress: impl Fn(&T, f64, f64) -> Result<Option<usize>>,
) -> Result<()> {
    let (path, near) = query.near().expect("proximity query");
    let residual = query.without_near();
    let multikey = crate::write_scan::multikey(index);
    let mut seen = RecordSet::new();
    let mut slots = Slots::new(1);
    let mut search = super::search::Search::new(tx, near, index, query)?;
    while let Some((plan, lower, upper)) = search.next()? {
        let mut scan = Scan::new(plan, false, multikey, 0);
        let mut work = Stats::default();
        let mut buffered = 0;
        loop {
            work.works += 1;
            let (key, record) = match scan.work(tx, index, &mut slots)? {
                Step::Advanced(pair) => pair,
                Step::NeedTime => continue,
                Step::Eof => break,
            };
            if !search.key_may_match(&key)? {
                continue;
            }
            work.visited += 1;
            let Some(document) = tx.fetch_secondary_reference(index, &key, &record)? else {
                continue;
            };
            work.docs += 1;
            if let Some(filter) = search.key_filter() {
                if !filter.matches(&document)? {
                    continue;
                }
            }
            // Explain exposes the residual as a separate FETCH above
            // the ordered geographic source, including rejected rows.
            if profile.is_none() && !residual.matches(&document)? {
                continue;
            }
            let Some(hit) = near.closest_location(&document, path)? else {
                continue;
            };
            let distance = hit.distance;
            if distance > near.max
                || (distance < near.min
                    && (matches!(near.units, super::Units::Planar) || distance >= lower))
            {
                // Spherical coverings can fetch a neighboring cell
                // outside the requested distance. The queue discards
                // that record when the actual distance is checked.
                if !matches!(near.units, super::Units::Planar) {
                    work.matched += 1;
                    buffered += 1;
                }
                continue;
            }
            work.matched += 1;
            // An earlier ring can find the record before its distance is
            // reached. Only queue it once while it is pending. A later key
            // for an already released record enters the heap and is discarded
            // when popped, which affects equal-distance ties.
            if multikey && distance >= lower && !seen.insert(record.dedup_key())? {
                continue;
            }
            buffered += 1;
            if !push(
                target,
                Candidate {
                    record,
                    document,
                    distance,
                    lower,
                },
            )? {
                return Ok(());
            }
        }
        if let Some(profile) = &mut profile {
            work.keys = scan.stats.keys as u64;
            work.seeks = scan.stats.seeks as u64;
            work.checks = scan.stats.duplicate_checks as u64;
            work.duplicates = scan.stats.duplicates as u64;
            let interval = search.interval(profile.last().map(|(_, _, r)| r.upper), buffered);
            profile.push((scan.plan, work, interval));
        }
        let Some(rows) = progress(target, lower, upper)? else {
            break;
        };
        search.adjust(rows);
    }
    Ok(())
}

pub(crate) fn visit(
    tx: &mut DocumentTransaction<'_>,
    index: &Index,
    query: &Query,
    mut visitor: impl FnMut(&Document) -> Result<bool>,
) -> Result<()> {
    // Neither count nor distinct requires ordered output. Do not buffer
    // document payloads or spill sorted runs to obtain a cardinality.
    scan(
        tx,
        index,
        query,
        &mut (),
        None,
        |_, candidate| {
            if candidate.distance < candidate.lower {
                return Ok(true);
            }
            visitor(&candidate.document)
        },
        |_, _, _| Ok(Some(0)),
    )
}

pub(crate) fn ordered(
    tx: &mut DocumentTransaction<'_>,
    index: &Index,
    query: &Query,
    allow_disk: bool,
    top: Option<usize>,
) -> Result<Sorted> {
    order_by_distance(tx, index, query, allow_disk, top, None, |candidate| {
        candidate.document
    })
}

pub(super) fn measured(
    tx: &mut DocumentTransaction<'_>,
    index: &Index,
    query: &Query,
    allow_disk: bool,
    top: Option<usize>,
    profile: &mut Measurements,
) -> Result<Sorted> {
    order_by_distance(
        tx,
        index,
        query,
        allow_disk,
        top,
        Some(profile),
        |candidate| candidate.document,
    )
}

pub(crate) fn ordered_references(
    tx: &mut DocumentTransaction<'_>,
    index: &Index,
    query: &Query,
) -> Result<Sorted> {
    // Writes cross transaction boundaries. Keep only physical identities
    // with their incarnations and fetch the live document at selection time.
    order_by_distance(tx, index, query, true, None, None, |candidate| {
        bson::doc! {"ref": bson::Binary {
            subtype:bson::spec::BinarySubtype::Generic,
            bytes:candidate.record.dedup_key(),
        }}
    })
}

fn order_by_distance(
    tx: &mut DocumentTransaction<'_>,
    index: &Index,
    query: &Query,
    allow_disk: bool,
    top: Option<usize>,
    profile: Option<&mut Measurements>,
    payload: impl Fn(Candidate) -> Document,
) -> Result<Sorted> {
    let residual = if profile.is_some() && top.is_some() {
        let mut filter = query.without_near();
        filter.simplify_explain_residual();
        (!filter.match_all()).then_some(filter)
    } else {
        None
    };
    let mut sorter = Sorter::distances(allow_disk, top.filter(|_| residual.is_none()));
    scan(
        tx,
        index,
        query,
        &mut sorter,
        profile,
        |sorter, candidate| {
            let (distance, lower) = (candidate.distance, candidate.lower);
            let doc = if distance < lower {
                Document::new()
            } else {
                payload(candidate)
            };
            sorter.push_distance(doc, distance, lower)?;
            Ok(true)
        },
        |sorter, lower, radius| {
            let done = match (&residual, top) {
                (Some(filter), Some(limit)) => sorter.enough_matching(radius, limit, filter)?,
                _ => sorter.enough_within(radius),
            };
            if done {
                Ok(None)
            } else {
                sorter.interval_population(lower, radius).map(Some)
            }
        },
    )?;
    sorter.finish()
}
