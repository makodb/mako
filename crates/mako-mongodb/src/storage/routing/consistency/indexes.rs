//! Keep local index definitions from the same snapshot as chunk ownership.
//! Finish peer reads after releasing the storage transaction.
use super::*;

type Indexes = BTreeMap<String, Document>;

struct Shared {
    ns: String,
    owner: String,
    address: String,
    local: Indexes,
}

pub(crate) struct CatalogCheck {
    pub(super) output: SnapshotWriter,
    pending: Vec<Shared>,
}

impl CatalogCheck {
    pub(super) fn new() -> Result<Self> {
        Ok(Self {
            output: SnapshotWriter::new()?,
            pending: Vec::new(),
        })
    }

    pub(super) fn collect(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        ns: &str,
        meta: Collection,
        bounds: &[Document],
    ) -> Result<()> {
        let mut peer = None;
        for chunk in bounds {
            let name = chunk.get_str("shard").map_err(|_| invalid())?;
            if name != "config" && peer.replace(name).is_some_and(|other| name != other) {
                return Err(invalid());
            }
        }
        let Some(owner) = peer else { return Ok(()) };
        let shard = tx
            .get("config", "shards", &Bson::String(owner.into()))?
            .filter(|row| row.get_i32("state") == Ok(1))
            .ok_or_else(invalid)?;
        let address = shard.get_str("host").map_err(|_| invalid())?.to_owned();
        let (_, coll) = ns.split_once('.').ok_or_else(invalid)?;
        let mut local = Indexes::new();
        if !meta.idless(coll) && !meta.options.contains_key("timeseries") {
            insert(&mut local, meta.identifier_spec())?;
        }
        for index in meta.indexes {
            if index.build.is_none() {
                insert(&mut local, index.spec)?;
            }
        }
        self.pending.push(Shared {
            ns: ns.into(),
            owner: owner.into(),
            address,
            local,
        });
        Ok(())
    }

    pub(crate) fn finish(
        mut self,
        mut read: impl FnMut(&str, &str, &str) -> Result<Indexes>,
    ) -> Result<Snapshot> {
        let _binary = crate::collation::Collation::default().enter();
        for shared in self.pending {
            crate::session_cache::check_interrupt()?;
            let (db, name) = shared.ns.split_once('.').ok_or_else(invalid)?;
            let other = read(&shared.address, db, name)?;
            let names: BTreeSet<_> = shared.local.keys().chain(other.keys()).collect();
            for name in names {
                if let Some(info) =
                    difference(name, &shared.owner, shared.local.get(name), other.get(name))?
                {
                    self.output.push(&doc! {
                        "type":"InconsistentIndex",
                        "description":"Index definitions differ across shards owning chunks",
                        "details":{"namespace":&shared.ns,"info":info}
                    })?;
                }
            }
        }
        self.output.finish()
    }
}

fn insert(indexes: &mut Indexes, spec: Document) -> Result<()> {
    let name = spec.get_str("name").map_err(|_| invalid())?.to_owned();
    if indexes.insert(name, spec).is_some() {
        return Err(invalid());
    }
    Ok(())
}

fn difference(
    name: &str,
    owner: &str,
    local: Option<&Document>,
    other: Option<&Document>,
) -> Result<Option<Document>> {
    let mut props = Vec::new();
    let mut missing = Vec::new();
    match (local, other) {
        (None, None) => return Err(invalid()),
        (None, Some(_)) => missing.push("config"),
        (Some(_), None) => missing.push(owner),
        (Some(a), Some(b)) => {
            for (this, that) in [(a, b), (b, a)] {
                for (key, value) in this {
                    if matches!(key.as_str(), Some("ns" | "name")) {
                        continue;
                    }
                    if let Some(peer) = that.get(key) {
                        if crate::compare::compare(value, peer)?.is_eq() {
                            continue;
                        }
                    }
                    props.push(doc! {"k":key,"v":value});
                }
            }
            if props.is_empty() {
                return Ok(None);
            }
        }
    }
    Ok(Some(
        doc! {"indexName":name,"missingFromShards":missing,"inconsistentProperties":props},
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_property_values_with_numeric_equality_and_ordered_keys() {
        let a = doc! {"key":{"a":1,"b":-1}, "expireAfterSeconds":600};
        let mut b = doc! {"expireAfterSeconds":600_i64, "key":{"a":1,"b":-1}};
        let info = |b: &Document| difference("expiry", "data", Some(&a), Some(b)).unwrap();
        assert!(info(&b).is_none());
        b.insert("expireAfterSeconds", 3600);
        assert_eq!(
            info(&b).unwrap(),
            doc! {"indexName":"expiry","missingFromShards":[],
            "inconsistentProperties":[{"k":"expireAfterSeconds","v":600},{"k":"expireAfterSeconds","v":3600}]}
        );
        b.insert("key", doc! {"b":-1,"a":1});
        assert_eq!(
            info(&b)
                .unwrap()
                .get_array("inconsistentProperties")
                .unwrap()
                .len(),
            4
        );
        for (left, right, missing) in [(Some(&a), None, "data"), (None, Some(&a), "config")] {
            assert_eq!(
                difference("expiry", "data", left, right).unwrap().unwrap(),
                doc! {"indexName":"expiry","missingFromShards":[missing],"inconsistentProperties":[]}
            );
        }
    }
}
