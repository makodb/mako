//! Mapped writes keep the logical authorization and reply namespace. Selection,
//! generation checks and conflict retries use the physical bucket records.
use super::*;
use crate::index_scan::Step;
use crate::storage::Worker;
use crate::timeseries::{
    bucket::{Measurement, Open},
    unpack::Rows,
    write::{single_update, Target},
    Series,
};

fn validate_generation(target: &Target, cursor: &crate::write_scan::Cursor) -> Result<()> {
    if cursor.generation() != Some(target.generation) {
        return Err(Error::new(
            175,
            "QueryPlanKilled",
            "collection was dropped or renamed",
        ));
    }
    Ok(())
}

fn size(series: &Series, bucket: &Document) -> Result<i64> {
    if let Ok(control) = bucket.get_document("control") {
        if let Ok(n) = control.get_i32("count") {
            if n > 0 && matches!(control.get_i32("version"), Ok(2 | 3)) {
                return Ok(n.into());
            }
        }
    }
    let mut rows = Rows::new(bucket.clone(), &series.time, None)?;
    let mut count = 0;
    while rows.next()?.is_some() {
        count += 1;
    }
    Ok(count)
}

impl Write<'_> {
    pub(crate) fn measurements(
        &self,
        store: &Store,
        worker: &mut Worker,
        context: &crate::expression::Context,
        bulk: bool,
    ) -> Result<Option<(i64, i64)>> {
        let Some(target) = store.write_series(worker, self.database, self.collection)? else {
            return Ok(None);
        };
        let Some(update) = self.update else {
            let mut prepared = self.prepare(store, context)?;
            let removed =
                prepared.delete_measurements(store, worker, &target, self.multi, false, bulk)?;
            return Ok(Some((removed.count, 0)));
        };
        let (query, update) = target.update(self.multi, self.upsert, self.query, update)?;
        let hint = self.hint.map(|v| match v {
            Bson::Document(d) if !d.contains_key("$natural") => Bson::Document(target.hint(d)),
            value => value.clone(),
        });
        let mut prepared = Write {
            collection: &target.physical,
            query: &query,
            update: Some(&update),
            hint: hint.as_ref(),
            ..*self
        }
        .prepare(store, context)?;
        let mut cursor = store.read_transaction(worker, |tx| {
            prepared.bucket_cursor(tx, &target, &prepared.query, &prepared.request.hint, bulk)
        })?;
        validate_generation(&target, &cursor)?;
        let (mut matched, mut modified) = (0, 0);
        loop {
            let mut count = 0;
            let Some(applied) =
                prepared.update_counted(store, worker, &mut cursor, false, |doc| {
                    count = size(&target.series, doc)?;
                    Ok(())
                })?
            else {
                break;
            };
            matched += count;
            if applied.modified {
                modified += count;
            }
            std::thread::yield_now();
        }
        Ok(Some((matched, modified)))
    }
}

impl Request<'_> {
    pub(crate) fn find_measurement(
        self,
        store: &Store,
        worker: &mut Worker,
        target: Target,
    ) -> Result<Document> {
        if !self.remove {
            return Err(single_update());
        }
        if self.sort.is_some_and(|s| !s.is_empty()) {
            return Err(crate::index_modify::invalid(
                "Cannot perform a findAndModify with a query and sort on a time-series collection.",
            ));
        }
        let mut prepared = self.prepare(store)?;
        let removed = prepared.delete_measurements(store, worker, &target, false, true, false)?;
        prepared.finish(Applied {
            image: removed.image,
            matched: removed.count != 0,
            inserted: None,
            modified: false,
        })
    }
}

#[derive(Default)]
struct Removed {
    count: i64,
    image: Option<Document>,
}

struct Rewrite {
    removed: Removed,
    // None deletes a fully consumed bucket.
    after: Option<Document>,
}

impl Prepared<'_> {
    fn bucket_cursor(
        &self,
        tx: &mut crate::storage::DocumentTransaction<'_>,
        target: &Target,
        predicate: &Query,
        hint: &Hint,
        logical: bool,
    ) -> Result<crate::write_scan::Cursor> {
        let _scope = self.ordering.enter();
        self.check_deadline()?;
        let db = self.request.database;
        let name = &target.physical;
        crate::write_scan::Cursor::new(
            tx,
            db,
            name,
            predicate.clone(),
            hint,
            self.request.strict,
            self.request.collation,
        )
        .map_err(|error| {
            error.with_plan_context(|attempted| {
                let context = crate::query::PlanContext {
                    collation: self.request.collation.filter(|d| !d.is_empty()),
                    ..crate::query::PlanContext::new(
                        db,
                        if logical {
                            name.strip_prefix(crate::timeseries::PREFIX).unwrap()
                        } else {
                            name
                        },
                        predicate,
                    )
                };
                if logical {
                    context.format()
                } else {
                    context.format_indexed(tx, attempted)
                }
            })
        })
    }

    fn rewrite_bucket(
        &self,
        target: &Target,
        bucket: &Document,
        multi: bool,
        image: bool,
    ) -> Result<Option<Rewrite>> {
        let series = &target.series;
        let invalid = || Error::bad_value("invalid time-series bucket control");
        let min = bucket
            .get_document("control")
            .and_then(|d| d.get_document("min"))
            .map_err(|_| invalid())?;
        let start = series.millis(min)?;
        let id = bucket.get_object_id("_id").map_err(|_| invalid())?;
        let mut open = Open::empty(start, bucket.get("meta").cloned(), id);
        let mut rows = Rows::new(bucket.clone(), &series.time, series.meta.as_deref())?;
        let mut removed = Removed::default();
        let mut kept = false;
        while let Some(row) = rows.next()? {
            self.check_deadline()?;
            if (multi || removed.count == 0) && self.query.matches(&row)? {
                removed.count += 1;
                if image {
                    removed.image = Some(row);
                }
            } else {
                // Extrema always use the collection ordering, even for a
                // statement with an overriding collation.
                let _physical = target.ordering.enter();
                open.push(series, Measurement::new(series, &row)?)?;
                kept = true;
            }
        }
        if removed.count == 0 {
            return Ok(None);
        }
        let after = if kept {
            Some(open.finish(series)?)
        } else {
            None
        };
        Ok(Some(Rewrite { removed, after }))
    }

    fn delete_measurements(
        &mut self,
        store: &Store,
        worker: &mut Worker,
        target: &Target,
        multi: bool,
        image: bool,
        bulk: bool,
    ) -> Result<Removed> {
        let _scope = self.ordering.enter();
        self.check_deadline()?;
        let db = self.request.database;
        let name = &target.physical;
        if let Some(q) = self.request.query {
            // Disallow text search and JavaScript in the residual matcher.
            Query::parse_catalog(q, &self.context.for_query())?;
        }
        if image {
            self.prepare_projection()?;
        }
        let (predicate, whole) = target.delete_predicate(&self.query)?;
        let translated;
        let hint = match &self.request.hint {
            Hint::Index(Bson::Document(pattern)) => {
                translated = Hint::Index(Bson::Document(target.hint(pattern)));
                &translated
            }
            hint => hint,
        };
        let mut cursor = store.read_transaction(worker, |tx| {
            self.bucket_cursor(tx, target, &predicate, hint, image || bulk)
        })?;
        validate_generation(target, &cursor)?;
        let mut total = Removed::default();
        let mut retry = None;
        loop {
            self.check_deadline()?;
            // Unpack at most one candidate at a time. No untrusted matcher
            // or projection runs while the write gate is held.
            let selected = store.read_transaction(worker, |tx| {
                cursor.validate(tx, db, name)?;
                loop {
                    self.check_deadline()?;
                    let (record, bucket) = if let Some(record) = retry.take() {
                        let Some(doc) = cursor.refetch(tx, &record)? else {
                            continue;
                        };
                        (record, doc)
                    } else {
                        match cursor.work(tx, db, name)? {
                            Step::Eof => return Ok(None),
                            Step::NeedTime => continue,
                            Step::Advanced(row) => row,
                        }
                    };
                    if cursor.already_updated(&record)? {
                        continue;
                    }
                    let rewrite = if multi && whole {
                        Rewrite {
                            removed: Removed {
                                count: size(&target.series, &bucket)?,
                                image: None,
                            },
                            after: None,
                        }
                    } else if let Some(rewrite) =
                        self.rewrite_bucket(target, &bucket, multi, image)?
                    {
                        rewrite
                    } else {
                        continue;
                    };
                    let guard = tx.write_guard(db, name, Some(&bucket), Some(record.clone()))?;
                    return Ok(Some((record, bucket, rewrite, guard)));
                }
            })?;
            let Some((record, bucket, rewrite, guard)) = selected else {
                break;
            };
            let committed = store.transaction(worker, |tx| {
                self.check_deadline()?;
                cursor.validate(tx, db, name)?;
                if !tx.matches_write_guard(db, name, &guard)? {
                    return Ok(false);
                }
                store.forget_bucket(target.generation, &bucket)?;
                if let Some(after) = rewrite.after {
                    if crate::codec::encode(&after)?.len() > crate::MAX_BSON_BYTES {
                        return Err(Error::new(
                            10334,
                            "BSONObjectTooLarge",
                            "document exceeds 16 MiB",
                        ));
                    }
                    let (_, changed) = tx.update_scanned(
                        db,
                        name,
                        &record,
                        bucket,
                        crate::update::Applied {
                            log: crate::update::Log::Pipeline,
                            document: after,
                            modified: true,
                        },
                    )?;
                    if changed {
                        cursor.remember_update(&record)?;
                    }
                } else {
                    tx.find_modify_selected(db, name, Some(bucket), None, false, false)?;
                }
                Ok(true)
            })?;
            if !committed {
                retry = Some(record);
                continue;
            }
            total.count += rewrite.removed.count;
            if !multi {
                total.image = rewrite.removed.image;
                break;
            }
            std::thread::yield_now();
        }
        Ok(total)
    }
}
