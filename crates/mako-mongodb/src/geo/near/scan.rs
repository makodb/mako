//! Scan neighboring geographic cells with one record per document in each
//! interval. A multikey record keeps its closest distance across intervals.
use crate::error::Result;
use crate::index_scan::Step;
use crate::merge_slots::Slots;
use crate::query::Query;
use crate::record_set::RecordSet;
use crate::secondary_bounds::Plan;
use crate::secondary_scan::Index;
use crate::secondary_step::Scan;
use crate::sort::{Sorted, Sorter};
use crate::storage::{DocumentTransaction, RecordRef};
use bson::{Document, FieldPath};

struct Candidate {
    record: RecordRef,
    document: Document,
    distance: f64,
    lower: f64,
}

fn scan<T>(
    tx: &mut DocumentTransaction<'_>,
    index: &Index,
    query: &Query,
    target: &mut T,
    mut push: impl FnMut(&mut T, Candidate) -> Result<bool>,
    ready: impl Fn(&T, f64) -> bool,
) -> Result<()> {
    let (path, near) = query.near().expect("proximity query");
    let residual = query.without_near();
    let multikey = crate::write_scan::multikey(index);
    let mut seen = RecordSet::new();
    let mut slots = Slots::new(1);
    let leading =
        index.spec.get_document("key").unwrap().keys().next() == Some(&path.join_names("."));
    let mut search = super::search::Search::new(near, index)?;
    loop {
        let (plan, lower, upper) = if leading {
            let Some(wave) = search.next()? else { break };
            wave
        } else {
            (Plan::new(index, query)?, near.min, near.max)
        };
        let mut scan = Scan::new(plan, false, multikey, 0);
        loop {
            let (key, record) = match scan.work(tx, index, &mut slots)? {
                Step::Advanced(pair) => pair,
                Step::NeedTime => continue,
                Step::Eof => break,
            };
            let Some(document) = tx.fetch_secondary_reference(index, &key, &record)? else {
                continue;
            };
            if !residual.matches(&document)? {
                continue;
            }
            let Some(hit) = near.closest(&document, path)? else {
                continue;
            };
            let distance = hit.distance;
            // An earlier ring can find the record before its distance is
            // reached. Only queue it once while it is pending. A later key
            // for an already released record enters the heap and is discarded
            // when popped, which affects equal-distance ties.
            if multikey && distance >= lower && !seen.insert(record.dedup_key())? {
                continue;
            }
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
        if !leading || ready(target, upper) {
            break;
        }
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
        |_, candidate| {
            if candidate.distance < candidate.lower {
                return Ok(true);
            }
            visitor(&candidate.document)
        },
        |_, _| false,
    )
}

pub(crate) fn ordered(
    tx: &mut DocumentTransaction<'_>,
    index: &Index,
    query: &Query,
    allow_disk: bool,
    top: Option<usize>,
) -> Result<Sorted> {
    order_by_distance(tx, index, query, allow_disk, top, |candidate| {
        candidate.document
    })
}

pub(crate) fn ordered_references(
    tx: &mut DocumentTransaction<'_>,
    index: &Index,
    query: &Query,
) -> Result<Sorted> {
    // Writes cross transaction boundaries. Keep only physical identities
    // with their incarnations and fetch the live document at selection time.
    order_by_distance(tx, index, query, true, None, |candidate| {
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
    payload: impl Fn(Candidate) -> Document,
) -> Result<Sorted> {
    let mut sorter = Sorter::distances(allow_disk, top);
    scan(
        tx,
        index,
        query,
        &mut sorter,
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
        Sorter::enough_within,
    )?;
    sorter.finish()
}
