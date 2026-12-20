//! Range validation and split-point selection for a local recipient.
use super::*;
use crate::compare::compare_documents as compare;
use rand::Rng;
use std::cmp::Ordering;

fn bounds(zone: &Document) -> Result<(&Document, &Document)> {
    Ok((
        zone.get_document("min").map_err(|_| invalid())?,
        zone.get_document("max").map_err(|_| invalid())?,
    ))
}

fn range_error(min: &Document, max: &Document) -> Result<Error> {
    Ok(Error::bad_value(format!(
        "min: {} should be less than max: {}",
        format_key(min)?,
        format_key(max)?
    )))
}

fn sorted(mut docs: Vec<Document>, field: Option<&str>) -> Result<Vec<Document>> {
    let mut failure = None;
    docs.sort_by(|a, b| {
        let order = if let Some(k) = field {
            crate::compare::compare(&a[k], &b[k])
        } else {
            compare(a, b)
        };
        order.unwrap_or_else(|e| {
            failure = Some(e);
            Ordering::Equal
        })
    });
    if let Some(e) = failure {
        return Err(e);
    }
    Ok(docs)
}

fn rows(args: &Document, name: &str) -> Result<Option<Vec<Document>>> {
    args.get(name)
        .map(|v| {
            v.as_array()
                .ok_or_else(invalid)?
                .iter()
                .map(|v| v.as_document().cloned().ok_or_else(invalid))
                .collect()
        })
        .transpose()
}

pub(super) fn zones(args: &Document, existing: bool) -> Result<Vec<Document>> {
    let Some(input) = rows(args, "zones")? else {
        if existing {
            return Err(Error::bad_value("Must specify value for zones field"));
        }
        return Ok(Vec::new());
    };
    for zone in &input {
        let (min, max) = bounds(zone)?;
        if min.is_empty() {
            return Err(Error::bad_value("min field is empty"));
        }
        if max.is_empty() {
            return Err(Error::bad_value("max field is empty"));
        }
        if !compare(min, max)?.is_lt() {
            return Err(range_error(min, max)?);
        }
    }
    let input = sorted(input, Some("min"))?;
    for pair in input.windows(2) {
        if compare(bounds(&pair[0])?.1, bounds(&pair[1])?.0)?.is_gt() {
            return Err(Error::bad_value("Zone ranges must not overlap"));
        }
    }
    Ok(input)
}

pub(super) fn distribution(args: &Document, key: &Document) -> Result<Option<Vec<Document>>> {
    let Some(input) = rows(args, "shardDistribution")? else {
        return Ok(None);
    };
    let mut explicit = None;
    let mut targets = BTreeSet::new();
    for row in &input {
        let name = row.get_str("shard").map_err(|_| invalid())?;
        if name != "config" {
            return Err(Error::new(
                70,
                "ShardNotFound",
                format!("Shard {name} not found"),
            ));
        }
        let has = row.contains_key("min");
        if has != row.contains_key("max") {
            return Err(options(
                "ShardKeyRange should have a pair of min/max or none of them",
            ));
        }
        if explicit.replace(has).is_some_and(|before| before != has) {
            return Err(options(
                "All ShardKeyRanges should have the same min/max pattern",
            ));
        }
        if !has {
            if !targets.insert(name) {
                return Err(options(
                    "Non-explicit shardDistribution should have unique shardIds",
                ));
            }
            continue;
        }
        let (min, max) = bounds(row)?;
        for (field, bound) in [("min", min), ("max", max)] {
            if !bound.keys().eq(key.keys()) {
                return Err(options(format!(
                    "ShardKeyRange {field} should follow shard key's keyPattern"
                )));
            }
        }
    }
    if explicit != Some(true) {
        return Ok(Some(input));
    }
    // The reference checks coverage in key order, then constructs chunks
    // from the supplied upper bounds. Validate both before creating a job.
    let ordered = sorted(input.clone(), Some("min"))?;
    let mut previous = None;
    for row in &ordered {
        let (min, max) = bounds(row)?;
        if let Some(prev) = previous {
            if !compare(prev, min)?.is_eq() {
                return Err(options("ShardKeyRanges must be continuous"));
            }
        } else if !min.values().all(|v| matches!(v, Bson::MinKey)) {
            return Err(options(
                "ShardKeyRange must start at global min for the new shard key",
            ));
        }
        previous = Some(max);
    }
    if previous.is_some_and(|v| !v.values().all(|v| matches!(v, Bson::MaxKey))) {
        return Err(options(
            "ShardKeyRange must end at global max for the new shard key",
        ));
    }
    for pair in input.windows(2) {
        let (_, lo) = bounds(&pair[0])?;
        let (_, hi) = bounds(&pair[1])?;
        if !compare(lo, hi)?.is_lt() {
            return Err(range_error(lo, hi)?.with_code(9, "FailedToParse"));
        }
    }
    Ok(Some(input))
}

fn boundary(key: &Document, point: &Document) -> Result<()> {
    if !point.keys().eq(key.keys()) {
        return Err(Error::new(
            16634,
            "Location16634",
            format!(
                "field names of bound {} do not match those of keyPattern {}",
                format_key(point)?,
                format_key(key)?
            ),
        ));
    }
    Ok(())
}

fn explicit_points(
    distribution: &[Document],
    zones: &[Document],
    tags: &[Bson],
) -> Result<Vec<Document>> {
    let mut points = Vec::new();
    for row in distribution {
        let (min, max) = bounds(row)?;
        if !compare(min, max)?.is_lt() {
            return Err(range_error(min, max)?.with_code(9, "FailedToParse"));
        }
        if points.is_empty() {
            points.push(min.clone());
        }
        points.push(max.clone());
    }
    for zone in zones {
        let (lo, hi) = bounds(zone)?;
        let tag = zone.get_str("zone").map_err(|_| invalid())?;
        for pair in points.windows(2) {
            if compare(&pair[0], hi)?.is_lt() && compare(&pair[1], lo)?.is_gt() {
                let inside = !compare(&pair[0], lo)?.is_lt() && !compare(&pair[1], hi)?.is_gt();
                if !inside || !tags.iter().any(|v| v.as_str() == Some(tag)) {
                    return Err(options(format!("Specified zones and shardDistribution are conflicting with the existing shard/zone, shard configdoesn't belong to zone {}",if inside{tag}else{""})));
                }
            }
        }
    }
    Ok(points)
}

pub(super) struct Layout<'a> {
    pub key: &'a Document,
    pub count: i64,
    pub distribution: Option<&'a [Document]>,
    pub zones: &'a [Document],
}

impl Layout<'_> {
    pub fn points(
        &self,
        tx: &mut DocumentTransaction<'_>,
        db: &str,
        name: &str,
    ) -> Result<Vec<Document>> {
        if self.distribution == Some(&[]) {
            return Err(options("ShardDistribution should not be empty if provided"));
        }
        let shard = tx.config_shard()?.ok_or_else(invalid)?;
        let tags = shard.get_array("tags").map_or(&[][..], Vec::as_slice);
        let key = self.key;
        let mut points = vec![bound(key, Bson::MinKey), bound(key, Bson::MaxKey)];
        for zone in self.zones {
            let (min, max) = bounds(zone)?;
            for edge in [min, max] {
                boundary(key, edge)?;
                points.push(edge.clone());
            }
        }
        if let Some(ranges) = self
            .distribution
            .filter(|items| items[0].contains_key("min"))
        {
            return explicit_points(ranges, self.zones, tags);
        }
        for zone in self.zones {
            let tag = zone.get_str("zone").map_err(|_| invalid())?;
            if !tags.iter().any(|v| v.as_str() == Some(tag)) {
                return Err(Error::new(405,"CannotCreateChunkDistribution","The initial split policy is not able to find a chunk distribution that satisfies the given set of zones with the current shards"));
            }
        }
        if self.zones.is_empty() && key.values().next().and_then(Bson::as_str) == Some("hashed") {
            return Ok(points);
        }
        if self.count == 0 {
            return Err(Error::new(
                4952602,
                "Location4952602",
                "numInitialChunks should be > 0",
            ));
        }
        let count = usize::try_from(self.count).map_err(|_| {
            Error::new(
                28747,
                "Location28747",
                "size argument to $sample must not be negative",
            )
        })?;
        let mut ordered = Vec::new();
        for p in sorted(points, None)? {
            if let Some(last) = ordered.last() {
                if compare(last, &p)?.is_eq() {
                    continue;
                }
            }
            ordered.push(p);
        }
        // Zone boundaries are mandatory, even when fewer chunks were requested.
        if ordered.len() > count {
            return Ok(ordered);
        }
        let mut remaining = count + 1 - ordered.len();
        let mut extra = Vec::new();
        for block in self.sample(tx, db, name, count)?.chunks(SAMPLES) {
            let p = block.last().ok_or_else(invalid)?;
            if let Some(last) = extra.last() {
                if compare(last, p)?.is_eq() {
                    continue;
                }
            }
            let mut err = None;
            let found = ordered.binary_search_by(|point| {
                compare(point, p).unwrap_or_else(|e| {
                    err = Some(e);
                    Ordering::Equal
                })
            });
            if let Some(e) = err {
                return Err(e);
            }
            if found.is_ok() {
                continue;
            }
            extra.push(p.clone());
            remaining -= 1;
            if remaining == 0 {
                ordered.extend(extra);
                return sorted(ordered, None);
            }
        }
        let possible = count - remaining;
        Err(Error::new(4952606,"Location4952606",format!("The shard key provided does not have enough cardinality to make the required number of chunks of {count}, it can only make {possible} chunks")))
    }

    /// Reservoir sampling keeps only shard keys and never allocates from the
    /// requested chunk count. MongoDB 8.0.38 selects each tenth key and the
    /// final key of a short block, even with numSamplesPerChunk supplied.
    fn sample(
        &self,
        tx: &mut DocumentTransaction<'_>,
        db: &str,
        name: &str,
        count: usize,
    ) -> Result<Vec<Document>> {
        let goal = count.saturating_mul(SAMPLES);
        let mut sample = Vec::new();
        let mut seen = 0usize;
        let mut retained = 0usize;
        let mut rng = rand::rng();
        tx.visit_documents_after(
            db,
            name,
            None,
            ScanOrder::Natural(false).into(),
            |_, record| {
                let index = if seen < goal {
                    seen
                } else {
                    rng.random_range(0..=seen)
                };
                seen += 1;
                if index >= goal {
                    return Ok(true);
                }
                let point = chunks::shard_key(self.key, &record)?;
                let size = crate::codec::encode(&point)?.len() + std::mem::size_of::<Document>();
                if index == sample.len() {
                    sample.push((point, size));
                } else {
                    retained -= sample[index].1;
                    sample[index] = (point, size);
                }
                retained += size;
                if retained > 100 * 1024 * 1024 {
                    return Err(Error::new(
                        292,
                        "QueryExceededMemoryLimitNoDiskUseAllowed",
                        "Resharding key samples exceeded the in-memory sort limit",
                    ));
                }
                Ok(true)
            },
        )?;
        sorted(sample.into_iter().map(|(p, _)| p).collect(), None)
    }
}

const SAMPLES: usize = 10;
