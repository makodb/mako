//! Full-population shard key characteristics on a replica. One ordered
//! index walk suffices for exact frequencies and bounded top-k storage.

use super::*;
use crate::index_bounds::Bounds;

const TOP: usize = 5;
const DEFAULT_SIZE: i64 = 10_000_000;
const THRESHOLD: f64 = 0.7;

impl Store {
    pub(crate) fn analyze_shard_key(
        &self,
        worker: &mut Worker,
        cmd: &Document,
    ) -> Result<Document> {
        let (db, name) = cmd
            .get_str("analyzeShardKey")
            .ok()
            .and_then(|ns| ns.split_once('.'))
            .filter(|(_, name)| !name.is_empty())
            .ok_or_else(|| Error::bad_value("Expected a collection namespace"))?;
        if self.config_server() {
            return Err(Error::unsupported(
                "Direct sharded member analysis is unavailable",
            ));
        }
        let key = cmd
            .get_document("key")
            .map_err(|_| Error::bad_value("A shard key is required"))?;
        let field = key
            .keys()
            .next()
            .and_then(|k| k.as_str())
            .ok_or_else(|| Error::bad_value("Expected a shard key field"))?;
        if key.len() != 1 || field.contains('.') || key.get_str(field) == Ok("hashed") {
            return Err(Error::unsupported(
                "Analysis requires one ascending top-level key",
            ));
        }
        let limit = match (cmd.get("sampleRate"), cmd.get("sampleSize")) {
            (Some(_), Some(_)) => {
                return Err(Error::bad_value("Choose either sampleRate or sampleSize"))
            }
            (Some(rate), None) => {
                if crate::arithmetic::as_double(rate) != Some(1.0) {
                    return Err(Error::unsupported("Analysis requires a full sample"));
                }
                i64::MAX
            }
            (None, Some(size)) => crate::key::numeric_integer(size)?
                .filter(|n| *n > 0)
                .ok_or_else(|| Error::bad_value("A sample size must be a positive integer"))?,
            (None, None) => DEFAULT_SIZE,
        };
        if cmd.get_bool("keyCharacteristics") == Ok(false)
            || cmd.get_bool("readWriteDistribution") != Ok(false)
        {
            return Err(Error::unsupported(
                "Only key characteristics are available. Disable readWriteDistribution",
            ));
        }
        let _simple = crate::collation::Collation::default().enter();
        self.read_transaction(worker, |tx| {
            let meta = tx
                .lookup_collection(db, name)?
                .ok_or_else(|| Error::new(26, "NamespaceNotFound", "No collection to analyze"))?;
            if meta.options.contains_key("timeseries")
                || meta.options.contains_key("encryptedFields")
            {
                return Err(Error::unsupported(
                    "Analysis requires an ordinary collection",
                ));
            }
            let identifier = meta.identifier_spec();
            let primary = std::iter::once((&meta.identifier, &identifier, true))
                .filter(|_| !meta.idless(name));
            let secondary = meta
                .indexes
                .iter()
                .filter(|idx| idx.build.is_none())
                .map(|idx| (&idx.id, &idx.spec, false));
            let mut candidate = None;
            for (id, spec, primary) in primary.chain(secondary) {
                if spec.get_bool("hidden") == Ok(true)
                    || spec.get_bool("sparse") == Ok(true)
                    || spec.contains_key("partialFilterExpression")
                    || spec
                        .get_document("collation")
                        .is_ok_and(|c| c.get_str("locale") != Ok("simple"))
                {
                    continue;
                }
                let pattern = spec.get_document("key").expect("catalog index");
                if pattern.len() != 1
                    || pattern.get(field).and_then(crate::arithmetic::as_double) != Some(1.)
                {
                    continue;
                }
                let mut tree = if primary {
                    Tree::primary(&mut tx.inner, tx.table, &meta, true)?
                } else {
                    Tree::secondary(&mut tx.inner, tx.table, *id, spec, true)?
                };
                if !tree.root()?.is_some_and(|root| root.ready)
                    || !primary
                        && !tree
                            .multikey_paths()?
                            .is_some_and(|paths| paths.iter().all(BTreeSet::is_empty))
                {
                    continue;
                }
                let unique = primary || spec.get_bool("unique") == Ok(true);
                candidate = Some((id, spec, primary, unique));
                if unique {
                    break;
                }
            }
            let Some((id, spec, primary, unique)) = candidate else {
                return Err(Error::bad_value("No supported index for this candidate"));
            };
            let mut tree = if primary {
                Tree::primary(&mut tx.inner, tx.table, &meta, true)?
            } else {
                Tree::secondary(&mut tx.inner, tx.table, *id, spec, true)?
            };
            let mut metrics = Characteristics::default();
            tree.visit_bounds_skipping(&Bounds::all(), None, false, &mut 0, |_, mut row, id| {
                crate::session_cache::check_interrupt()?;
                if metrics.total == limit {
                    return Err(Error::unsupported("Analysis requires a full sample"));
                }
                let bytes = crate::codec::encode(&row)?.len() as i64;
                let value = row.remove(field).unwrap_or(Bson::Null);
                metrics.observe(value, bytes, id.filter(|_| meta.sequenced()))?;
                Ok(true)
            })?;
            metrics.finish(field, unique)
        })
    }
}

#[derive(Default)]
struct Characteristics {
    total: i64,
    bytes: i64,
    distinct: i64,
    group: Option<(Bson, i64)>,
    top: Vec<(Bson, i64)>,
    correlation: Correlation,
}

impl Characteristics {
    fn observe(&mut self, value: Bson, bytes: i64, record_id: Option<i64>) -> Result<()> {
        self.total += 1;
        self.bytes = self
            .bytes
            .checked_add(bytes)
            .ok_or_else(|| Error::bad_value("Collection size exceeds the measurement range"))?;
        if let Some(record) = record_id {
            self.correlation.add(record);
        }
        if let Some((last, count)) = &mut self.group {
            if crate::compare::compare(last, &value)?.is_eq() {
                *count += 1;
                return Ok(());
            }
            self.close_group();
        }
        self.group = Some((value, 1));
        Ok(())
    }

    fn close_group(&mut self) {
        let Some(group) = self.group.take() else {
            return;
        };
        self.distinct += 1;
        let rank = self.top.partition_point(|(_, n)| *n >= group.1);
        if rank < TOP {
            self.top.insert(rank, group);
            self.top.truncate(TOP);
        }
    }

    fn finish(mut self, field: &str, unique: bool) -> Result<Document> {
        if self.total == 0 {
            return Err(Error::bad_value("Cannot analyze an empty collection"));
        }
        self.close_group();
        let mut values = Vec::with_capacity(self.top.len());
        for (value, frequency) in self.top {
            let mut key = Document::new();
            key.insert(field, value);
            if crate::codec::encode(&key)?.len() > 15 * 1024 * 1024 / TOP {
                return Err(Error::unsupported(
                    "Oversize shard key reporting is unavailable",
                ));
            }
            values.push(doc! {"value": key, "frequency": frequency});
        }
        Ok(doc! {"keyCharacteristics":{
            "numDocsTotal": self.total,
            "numDocsSampled": self.total,
            "numOrphanDocs": 0_i64,
            "numDistinctValues": self.distinct,
            "avgDocSizeBytes": self.bytes / self.total,
            "isUnique": unique,
            "mostCommonValues": values,
            "monotonicity": self.correlation.result(self.total)
        }, "ok":1.0})
    }
}

/// Centered running sums for the correlation of ordered index position
/// with insertion sequence. No record list is retained.
#[derive(Default)]
struct Correlation {
    count: i64,
    mean_order: f64,
    mean_record: f64,
    order_variance: f64,
    record_variance: f64,
    covariance: f64,
}

impl Correlation {
    fn add(&mut self, id: i64) {
        self.count += 1;
        let x = self.count as f64;
        let y = id as f64;
        let dx = x - self.mean_order;
        let dy = y - self.mean_record;
        self.mean_order += dx / x;
        self.mean_record += dy / x;
        self.order_variance += dx * (x - self.mean_order);
        self.record_variance += dy * (y - self.mean_record);
        self.covariance += dx * (y - self.mean_record);
    }

    fn result(&self, total: i64) -> Document {
        let denominator = (self.order_variance * self.record_variance).sqrt();
        if self.count != total || denominator == 0.0 {
            return doc! {"type":"unknown"};
        }
        let r = (self.covariance / denominator).clamp(-1.0, 1.0);
        let category = if r.abs() >= THRESHOLD {
            "monotonic"
        } else {
            "not monotonic"
        };
        doc! {"type":category, "recordIdCorrelationCoefficient":r}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shard_analysis_merges_equal_numbers_and_retains_the_largest_groups() {
        let mut metrics = Characteristics::default();
        let mut id = 0;
        for k in 1..=9 {
            for i in 0..k {
                id += 1;
                let value = if i == 0 {
                    Bson::Int64(k)
                } else {
                    Bson::Int32(k as i32)
                };
                metrics.observe(value, 23, Some(id)).unwrap();
            }
        }
        let reply = metrics.finish("code", false).unwrap();
        let result = reply.get_document("keyCharacteristics").unwrap();
        assert_eq!(result.get_i64("numDistinctValues"), Ok(9));
        assert_eq!(result.get_i64("numDocsTotal"), Ok(45));
        let values = result.get_array("mostCommonValues").unwrap();
        assert_eq!(values.len(), 5);
        for (i, item) in values.iter().enumerate() {
            let entry = item.as_document().unwrap();
            let key = entry.get_document("value").unwrap();
            let n = 9 - i as i64;
            assert_eq!(key.get_i64("code"), Ok(n));
            assert_eq!(entry.get_i64("frequency"), Ok(n));
        }
    }

    #[test]
    fn shard_analysis_correlation_uses_all_record_ids_or_reports_unknown() {
        let mut measurement = Correlation::default();
        for record in [12, 10, 8, 6, 4] {
            measurement.add(record);
        }
        let reply = measurement.result(5);
        assert_eq!(reply.get_str("type"), Ok("monotonic"));
        assert_eq!(reply.get_f64("recordIdCorrelationCoefficient"), Ok(-1.0));
        assert_eq!(measurement.result(6), doc! {"type":"unknown"});
        let mut mixed = Correlation::default();
        for record in [1, 4, 3, 2] {
            mixed.add(record);
        }
        assert_eq!(mixed.result(4).get_str("type"), Ok("not monotonic"));
    }
}
