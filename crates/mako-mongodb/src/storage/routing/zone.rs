//! A zone may be declared before collection creation. Keep the original
//! field order, and pad a prefix only when the actual shard key is known.
use super::*;
use crate::{
    compare::compare_documents as compare,
    router::{
        chunk::field_value,
        collection::{bound, format_key, hashed},
        zone::Change,
    },
};

fn edge<'a>(range: &'a Document, name: &str) -> Result<&'a Document> {
    range.get_document(name).map_err(|_| invalid())
}

fn label(range: &Document) -> Result<&str> {
    range.get_str("tag").map_err(|_| invalid())
}

fn prefix(ns: &str, key: &Document, name: &str, value: &Document) -> Result<Document> {
    if value.len() > key.len() || !value.keys().zip(key.keys()).all(|(x, y)| x == y) {
        return Err(Error::new(
            61,
            "ShardKeyNotFound",
            format!(
                "{name}: {} is not a prefix of the shard key {} of ns: {ns}",
                format_key(value)?,
                format_key(key)?
            ),
        ));
    }
    let mut full = value.clone();
    for k in key.keys().skip(value.len()) {
        full.insert(k.clone(), Bson::MinKey);
    }
    Ok(full)
}

fn valid_hash(key: &Document, min: &Document, max: &Document) -> bool {
    key.iter().all(|(field, kind)| {
        kind.as_str() != Some("hashed")
            || [min, max].into_iter().all(|point| {
                matches!(
                    point.get(field),
                    Some(Bson::MinKey | Bson::MaxKey | Bson::Int64(_))
                )
            })
    })
}

fn validate_point(point: &Document) -> Result<()> {
    for (field, value) in point {
        let name = field.as_str().ok_or_else(invalid)?;
        if matches!(value, Bson::Array(_))
            || value.as_document().is_some_and(|d| {
                d.keys()
                    .any(|k| k.as_str().is_some_and(|s| s.starts_with('$')))
            })
        {
            return Err(Error::bad_value(format!(
                "Shard key element {} is not valid for storage",
                field_value(name, value)?
            )));
        }
    }
    Ok(())
}

fn range_string(min: &Document, max: &Document, tag: &str) -> Result<String> {
    Ok(format!(
        "{} -->> {}  on  {tag}",
        format_key(min)?,
        format_key(max)?
    ))
}

fn presplit_error(code: i32, name: &'static str, text: &str, zone: &str) -> Error {
    Error::new(code,name,format!("One or more zones are not defined in a manner that supports hashed pre-splitting. {text}, for zone {zone}"))
}

fn presplit_check(key: &Document, ranges: &[Document], empty: bool) -> Result<()> {
    if !empty || ranges.is_empty() || !hashed(key) {
        return Err(Error::new(31387,"Location31387","'presplitHashedZones' is only supported when the collection is empty, zones are set up and shard key pattern has a hashed field"));
    }
    let split = key
        .values()
        .position(|v| v.as_str() == Some("hashed"))
        .ok_or_else(invalid)?;
    if split == 0 {
        if ranges.len() != 1
            || edge(&ranges[0], "min")?
                .values()
                .any(|v| *v != Bson::MinKey)
            || edge(&ranges[0], "max")?
                .values()
                .any(|v| *v != Bson::MaxKey)
        {
            return Err(Error::new(31412,"Location31412","For hashed prefix shard keys, 'presplitHashedZones' is only supported when there is a single zone defined which covers entire shard key range"));
        }
        return Ok(());
    }
    for range in ranges {
        let lo = edge(range, "min")?;
        let hi = edge(range, "max")?;
        let zone = label(range)?;
        if lo
            .values()
            .take(split)
            .any(|v| matches!(v, Bson::MinKey | Bson::MaxKey))
        {
            return Err(presplit_error(31388,"Location31388","Cannot have MinKey or MaxKey in the lower bound for fields preceding the hashed field but found one",zone));
        }
        if lo.values().nth(split) != Some(&Bson::MinKey) {
            return Err(presplit_error(
                31389,
                "Location31389",
                "The hashed field value for lower bound must be MinKey",
                zone,
            ));
        }
        let mut distinct = false;
        for (a, b) in lo.values().zip(hi.values()).take(split) {
            distinct |= !crate::compare::compare(a, b)?.is_eq();
        }
        if !distinct {
            return Err(presplit_error(31390,"Location31390","The value preceding hashed field of the upper bound should be greater than that of lower bound",zone));
        }
    }
    Ok(())
}

impl DocumentTransaction<'_> {
    pub(crate) fn zone(&mut self, change: &Change<'_>) -> Result<()> {
        let _binary = crate::collation::Collation::default().enter();
        match *change {
            Change::Membership { shard, zone, add } => self.membership(shard, zone, add),
            Change::Range { ns, min, max, zone } => self.assign_zone(ns, min, max, zone),
        }
    }

    fn membership(&mut self, shard: &str, zone: &str, add: bool) -> Result<()> {
        let mut row = self
            .config_shard()?
            .filter(|_| shard == "config")
            .ok_or_else(|| {
                Error::new(70, "ShardNotFound", format!("shard {shard} does not exist"))
            })?;
        let mut tags = row.get_array("tags").cloned().unwrap_or_default();
        if add {
            if tags.iter().any(|v| v.as_str() == Some(zone)) {
                return Ok(());
            }
            tags.push(Bson::String(zone.into()));
        } else {
            if !self
                .routing_rows("tags", |r| r.get_str("tag") == Ok(zone))?
                .is_empty()
            {
                return Err(Error::new(
                    163,
                    "ZoneStillInUse",
                    "cannot remove a shard from zone if a chunk range is associated with it",
                ));
            }
            tags.retain(|v| v.as_str() != Some(zone));
        }
        row.insert("tags", tags);
        self.update_routing_row("shards", &row)
    }

    pub(super) fn zones(&mut self, ns: &str) -> Result<Vec<Document>> {
        let ranges = self.routing_rows("tags", |r| r.get_str("ns") == Ok(ns))?;
        sorted_ranges(ranges)
    }

    pub(in crate::storage) fn drop_zones(&mut self, select: impl Fn(&str) -> bool) -> Result<()> {
        let rows = self.routing_rows("tags", |r| r.get_str("ns").is_ok_and(&select))?;
        self.internal_write(|tx| {
            for row in rows {
                tx.delete("config", "tags", row.get("_id").ok_or_else(invalid)?)?;
            }
            Ok(())
        })
    }

    fn assign_zone(
        &mut self,
        ns: &str,
        a: &Document,
        b: &Document,
        tag: Option<&str>,
    ) -> Result<()> {
        validate_point(a)?;
        validate_point(b)?;
        let (db, coll) = ns.split_once('.').ok_or_else(invalid)?;
        let (key, min, max) = if let Some(row) = self.routing_entry(db, coll)? {
            let key = row.get_document("key").map_err(|_| invalid())?;
            let min = prefix(ns, key, "min", a)?;
            let max = prefix(ns, key, "max", b)?;
            if let Ok(series) = row.get_document("timeseriesFields") {
                let time = format!(
                    "control.min.{}",
                    series.get_str("timeField").map_err(|_| invalid())?
                );
                if min.get(&time) != Some(&Bson::MinKey) || max.get(&time) != Some(&Bson::MinKey) {
                    return Err(Error::new(72,"InvalidOptions","time field cannot be specified in the zone range for time-series collections"));
                }
            }
            if !valid_hash(key, &min, &max) {
                return Err(Error::new(72,"InvalidOptions",format!("there exists a field in the range {} -->> {} not of type NumberLong, MinKey, or MaxKey which corresponds to a hashed field in the shard key pattern {}",format_key(&min)?,format_key(&max)?,format_key(key)?)));
            }
            (key.clone(), min, max)
        } else {
            if !a.keys().eq(b.keys()) {
                return Err(Error::new(
                    61,
                    "ShardKeyNotFound",
                    format!(
                        "the shard key of min {} doesn't match with the shard key of max {}",
                        format_key(a)?,
                        format_key(b)?
                    ),
                ));
            }
            let key = a
                .keys()
                .map(|k| (k.clone(), Bson::Int32(1)))
                .collect::<Document>();
            (key, a.clone(), b.clone())
        };
        if let Some(zone) = tag {
            if !self.config_shard()?.is_some_and(|shard| {
                shard
                    .get_array("tags")
                    .is_ok_and(|tags| tags.iter().any(|v| v.as_str() == Some(zone)))
            }) {
                return Err(Error::new(
                    177,
                    "ZoneNotFound",
                    format!("zone {zone} does not exist"),
                ));
            }
        }
        for range in self.zones(ns)? {
            let lo = edge(&range, "min")?;
            let hi = edge(&range, "max")?;
            let same = compare(&min, lo)?.is_eq() && compare(&max, hi)?.is_eq();
            let Some(zone) = tag else {
                if same {
                    self.internal_write(|tx| {
                        tx.delete("config", "tags", range.get("_id").ok_or_else(invalid)?)
                    })?;
                    return Ok(());
                }
                continue;
            };
            if same && label(&range)? == zone {
                return Ok(());
            }
            if !hi.keys().eq(key.keys()) {
                crate::data_size::bound(&key, hi)?;
            }
            if compare(&min, hi)?.is_lt() && compare(lo, &max)?.is_lt() {
                return Err(Error::new(
                    178,
                    "RangeOverlapConflict",
                    format!(
                        "Zone range: {} is overlapping with existing: {}",
                        range_string(&min, &max, zone)?,
                        range_string(lo, hi, label(&range)?)?
                    ),
                ));
            }
        }
        if let Some(zone) = tag {
            self.internal_write(|tx| {
                tx.insert(
                    "config",
                    "tags",
                    &doc! {"_id":ObjectId::new(),"ns":ns,"min":min,"max":max,"tag":zone},
                )?;
                Ok(())
            })?;
        }
        Ok(())
    }

    pub(super) fn initial_bounds(
        &mut self,
        ns: &str,
        key: &Document,
        meta: &Collection,
        presplit: bool,
    ) -> Result<Vec<Document>> {
        let _binary = crate::collation::Collation::default().enter();
        let ranges = self.zones(ns)?;
        let mut points = vec![bound(key, Bson::MinKey)];
        let end = bound(key, Bson::MaxKey);
        if ranges.is_empty() && !presplit {
            points.push(end);
            return Ok(points);
        }
        let (first, last) = scan_range(&meta.id, None)?;
        let empty = self
            .inner
            .scan(self.table, &first, Some(&last), 1)?
            .is_empty();
        for range in &ranges {
            let lo = edge(range, "min")?;
            let hi = edge(range, "max")?;
            if !lo.keys().eq(key.keys()) || !hi.keys().eq(key.keys()) {
                return Err(Error::new(72,"InvalidOptions",format!(
                    "the proposed shard key {} does not match with the shard key of the existing zone {} -->> {}",
                    format_key(key)?,format_key(lo)?,format_key(hi)?)));
            }
            if !valid_hash(key, lo, hi) {
                return Err(Error::new(72,"InvalidOptions",format!(
                    "cannot do hash sharding with the proposed key {} because there exists a zone {} -->> {} whose boundaries are not of type NumberLong, MinKey or MaxKey",
                    format_key(key)?,format_key(lo)?,format_key(hi)?)));
            }
            if empty {
                for point in [lo, hi] {
                    match compare(points.last().ok_or_else(invalid)?, point)? {
                        std::cmp::Ordering::Less => points.push(point.clone()),
                        std::cmp::Ordering::Greater => return Err(invalid()),
                        std::cmp::Ordering::Equal => {}
                    }
                }
            }
        }
        if presplit {
            presplit_check(key, &ranges, empty)?;
        }
        if !compare(points.last().ok_or_else(invalid)?, &end)?.is_eq() {
            points.push(end);
        }
        Ok(points)
    }
}
