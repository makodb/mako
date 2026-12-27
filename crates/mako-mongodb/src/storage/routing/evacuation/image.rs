//! Canonical records, indexes and retained ranges in a proposed handoff.
use super::*;

#[derive(PartialEq)]
pub(crate) struct Image {
    pub(super) ns: String,
    pub(super) uuid: Uuid,
    pub(super) indexes: Vec<Document>,
    pub(super) previous: Vec<Document>,
    pub(crate) rows: Vec<Vec<u8>>,
}

/// Send canonical definitions, never source tree ids or unfinished builds.
/// Each ready tree is created locally before its first row is inserted.
pub(crate) fn supported_index(spec: &Document) -> bool {
    spec.get_i32("v") == Ok(2)
        && spec.keys().all(|k| {
            matches!(
                k.as_str(),
                Some("v" | "name" | "key" | "expireAfterSeconds")
            )
        })
        && spec.get_document("key").is_ok_and(|key| {
            key.len() == 1
                && key.iter().all(|(field, direction)| {
                    field
                        .as_str()
                        .is_some_and(|f| f != "_id" && !f.contains('$'))
                        && matches!(direction, Bson::Int32(1 | -1))
                })
        })
        && crate::index_spec::normalize(spec).is_ok_and(|normalized| &normalized == spec)
}

pub(super) fn ready_indexes(meta: &Collection) -> Option<Vec<Document>> {
    meta.indexes
        .iter()
        .map(|index| {
            (index.build.is_none() && supported_index(&index.spec)).then(|| index.spec.clone())
        })
        .collect()
}

impl Image {
    pub(in crate::storage::routing) fn transfer(
        ns: &str,
        meta: &Collection,
        previous: Vec<Document>,
        rows: Vec<Vec<u8>>,
    ) -> Result<Self> {
        let indexes =
            ready_indexes(meta).ok_or_else(|| Error::unsupported("Unsupported range index"))?;
        let mut bytes: usize = rows.iter().map(Vec::len).sum();
        for spec in indexes.iter().chain(&previous) {
            bytes += codec::encode(spec)?.len();
        }
        if bytes > movement::COPY_BYTES || previous.len() > movement::COPY_ROWS {
            return Err(Error::unsupported(
                "Range transfer exceeds the paired shard copy limit",
            ));
        }
        Ok(Self {
            ns: ns.into(),
            uuid: meta.uuid,
            indexes,
            previous,
            rows,
        })
    }

    pub(in crate::storage::routing) fn needs_initial_indexes(&self) -> bool {
        self.previous.is_empty() && !self.indexes.is_empty()
    }

    pub(crate) fn document(&self) -> Result<Document> {
        let documents = self
            .rows
            .iter()
            .map(|b| codec::decode(b))
            .collect::<Result<Vec<_>>>()?;
        let mut body = doc! {"ns":&self.ns, "uuid":self.uuid, "indexes":self.indexes.clone(), "documents":documents};
        if !self.previous.is_empty() {
            body.insert("previous", self.previous.clone());
        }
        Ok(body)
    }

    /// Only exclude rows already owned by this recipient. Any other
    /// existing rows have to form an exact retry of the offered image.
    pub(super) fn already_owned(&self, record: &Document) -> Result<bool> {
        let key = record.get("_id").ok_or_else(invalid)?;
        for bounds in &self.previous {
            if !crate::compare::compare(key, &bounds["min"])?.is_lt()
                && crate::compare::compare(key, &bounds["max"])?.is_lt()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) fn parse(body: &Document) -> Result<Self> {
        let ns = body.get_str("ns").map_err(|_| invalid())?;
        let (db, name) = ns.split_once('.').ok_or_else(invalid)?;
        let docs = body.get_array("documents").map_err(|_| invalid())?;
        let specs = body.get_array("indexes").map_err(|_| invalid())?;
        if body.len() != 4 + usize::from(body.contains_key("previous"))
            || specs.len() > 63
            || matches!(db, "" | "admin" | "local" | "config")
            || name.is_empty()
            || name.starts_with("system.")
            || docs.len() > movement::COPY_ROWS
        {
            return Err(invalid());
        }
        crate::request_metadata::database_name(db.as_bytes())?;
        let mut indexes = Vec::with_capacity(specs.len());
        let mut bytes = 0;
        let mut previous = Vec::new();
        if let Some(v) = body.get("previous") {
            let ranges = v
                .as_array()
                .filter(|v| !v.is_empty() && v.len() <= movement::COPY_ROWS)
                .ok_or_else(invalid)?;
            let mut last = &Bson::MinKey;
            for entry in ranges {
                let range = entry
                    .as_document()
                    .filter(|d| d.len() == 2)
                    .ok_or_else(invalid)?;
                let lo = range.get("min").ok_or_else(invalid)?;
                let hi = range.get("max").ok_or_else(invalid)?;
                if !matches!(lo, Bson::Int32(_) | Bson::Int64(_) | Bson::MinKey)
                    || !matches!(hi, Bson::Int32(_) | Bson::Int64(_) | Bson::MaxKey)
                    || crate::compare::compare(last, lo)?.is_gt()
                    || !crate::compare::compare(lo, hi)?.is_lt()
                {
                    return Err(invalid());
                }
                last = hi;
                bytes += codec::encode(range)?.len();
                previous.push(range.clone());
            }
        }
        for item in specs {
            let spec = item
                .as_document()
                .filter(|s| supported_index(s))
                .ok_or_else(invalid)?;
            bytes += codec::encode(spec)?.len();
            if bytes > movement::COPY_BYTES {
                return Err(invalid());
            }
            indexes.push(spec.clone());
        }
        let mut image = Self {
            ns: ns.into(),
            uuid: Uuid::from_bytes(round::uuid(body)?),
            indexes,
            previous,
            rows: Vec::with_capacity(docs.len()),
        };
        for doc in docs {
            let doc = doc
                .as_document()
                .filter(|d| d.contains_key("_id"))
                .ok_or_else(invalid)?;
            let raw = codec::encode(doc)?;
            bytes += raw.len();
            if bytes > movement::COPY_BYTES || image.already_owned(doc)? {
                return Err(invalid());
            }
            image.rows.push(raw);
        }
        Ok(image)
    }
}
