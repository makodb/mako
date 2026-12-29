//! Dropped namespaces retain a durable scan position so cleanup does not seek
//! through the same deleted index prefixes in every transaction.
use super::*;

const KINDS: [u8; 9] = [
    1,
    identifier_index::NODE_KIND,
    identifier_index::ENTRY_KIND,
    RECORD_GENERATION_KIND,
    RECORD_LOCATOR_ID_KIND,
    RECORD_LOCATOR_KIND,
    identifier_index::MULTIKEY_KIND,
    COLLECTION_REVISION_KIND,
    CAPPED_USAGE_KIND,
];
const VERSION: u8 = 1;
// Rebuilding a legacy _id tree must never visit the live record, locator,
// incarnation or revision prefixes that share its storage namespace.
const INDEX_ONLY: u8 = 2;
const RETRY_ONLY: u8 = 3;

pub(super) fn trees(meta: &Collection) -> impl Iterator<Item = &[u8; 12]> {
    std::iter::once(&meta.id)
        .chain((meta.identifier != meta.id).then_some(&meta.identifier))
        .chain(meta.indexes.iter().map(|index| &index.id))
}
const INDEX_KINDS: [u8; 3] = [
    identifier_index::NODE_KIND,
    identifier_index::ENTRY_KIND,
    identifier_index::MULTIKEY_KIND,
];

fn invalid() -> Error {
    Error::new(1, "InternalError", "invalid collection cleanup marker")
}

impl DocumentTransaction<'_> {
    pub(super) fn retire_statements(&mut self, id: &[u8; 12]) -> Result<()> {
        let mut start = vec![RETRY_ONLY];
        start.extend(identifier_index::prefix(retry::STATEMENT, id));
        self.inner
            .put(self.table, &identifier_index::prefix(2, id), &start)?;
        Ok(())
    }

    pub(super) fn retire_identifier_tree(&mut self, id: &[u8; 12]) -> Result<()> {
        let mut start = vec![INDEX_ONLY];
        start.extend(identifier_index::prefix(INDEX_KINDS[0], id));
        self.inner
            .put(self.table, &identifier_index::prefix(2, id), &start)?;
        Ok(())
    }

    pub(super) fn reclaim_collection_batch(&mut self) -> Result<bool> {
        let Some((marker, resume)) = self.inner.scan(self.table, &[2], Some(&[3]), 1)?.pop() else {
            return Ok(false);
        };
        let id: [u8; 12] = marker
            .get(1..)
            .and_then(|v| v.try_into().ok())
            .ok_or_else(invalid)?;
        // Empty values are the original on-disk format. New values contain a
        // format version followed by the inclusive start of the next scan.
        let version = resume.first().copied().unwrap_or(VERSION);
        let kinds = match version {
            VERSION => KINDS.as_slice(),
            INDEX_ONLY => INDEX_KINDS.as_slice(),
            RETRY_ONLY => &[retry::STATEMENT],
            _ => return Err(invalid()),
        };
        let mut start = if resume.is_empty() {
            identifier_index::prefix(kinds[0], &id)
        } else {
            if resume.len() > MAX_KEY_BYTES + 1 {
                return Err(invalid());
            }
            resume[1..].to_vec()
        };
        if start.get(1..13) != Some(id.as_slice()) {
            return Err(invalid());
        }
        let mut kind = kinds
            .iter()
            .position(|k| *k == start[0])
            .ok_or_else(invalid)?;
        let mut deleted = 0;
        while kind < kinds.len() && deleted < 4 {
            let upper = prefix_successor(&identifier_index::prefix(kinds[kind], &id));
            let next = self.inner.scan(self.table, &start, Some(&upper), 1)?.pop();
            if let Some((key, _)) = next {
                self.inner.delete(self.table, &key)?;
                deleted += 1;
                start = exclusive_after(&key);
                if start < upper {
                    continue;
                }
            }
            // An exhausted prefix never needs to be scanned again. Namespace
            // identity checks prevent writers from restoring dropped records.
            kind += 1;
            if let Some(kind) = kinds.get(kind) {
                start = identifier_index::prefix(*kind, &id);
            }
        }
        if kind == kinds.len() {
            self.inner.delete(self.table, &marker)?;
        } else {
            let mut resume = vec![version];
            resume.extend(start);
            self.inner.put(self.table, &marker, &resume)?;
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_progress_commits_with_deletions_and_survives_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let id = [7; 12];
        let marker = identifier_index::prefix(2, &id);
        let mut expected = Vec::new();
        // Deliberately include namespace roots, ordinary records and a maximum
        // key ending in FF. Its successor crosses directly to the next kind.
        for kind in [1, 5, 6, 7, 8, 9, 10, 11] {
            expected.push(identifier_index::prefix(kind, &id));
            for suffix in [0, 1, 8, 255] {
                let mut key = identifier_index::prefix(kind, &id);
                key.push(suffix);
                expected.push(key);
            }
        }
        let mut largest = identifier_index::prefix(6, &id);
        largest.resize(MAX_KEY_BYTES, 255);
        expected.push(largest);
        expected.sort();
        let all = expected.clone();
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| {
                    tx.queue_cleanup(&id)?;
                    for key in &all {
                        tx.inner.put(tx.table, key, b"old")?;
                    }
                    for kind in [1, 5, 6, 7, 8, 9, 10, 11] {
                        tx.inner.put(
                            tx.table,
                            &identifier_index::prefix(kind, &[8; 12]),
                            b"live",
                        )?;
                    }
                    Ok(())
                })
                .unwrap();
        }
        let mut previous = Vec::new();
        for batch in 0..12 {
            // Reopen between every batch. The marker and deleted keys must
            // remain consistent even across an aborted cleanup transaction.
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            let before = store
                .transaction(&mut worker, |tx| Ok(tx.inner.get(tx.table, &marker)?))
                .unwrap();
            if !expected.is_empty() {
                let aborted: Result<()> = store.transaction(&mut worker, |tx| {
                    assert!(tx.reclaim_collection_batch()?);
                    Err(Error::bad_value("abort cleanup"))
                });
                assert!(aborted.is_err());
                store
                    .transaction(&mut worker, |tx| {
                        assert_eq!(tx.inner.get(tx.table, &marker)?, before);
                        for key in &expected {
                            assert_eq!(tx.inner.get(tx.table, key)?, Some(b"old".to_vec()));
                        }
                        Ok(())
                    })
                    .unwrap();
            }
            let progress = store.reclaim_batch(&mut worker).unwrap();
            let removed = expected.len().min(4);
            expected.drain(..removed);
            store
                .transaction(&mut worker, |tx| {
                    for key in &all {
                        assert_eq!(
                            tx.inner.get(tx.table, key)?.is_some(),
                            expected.contains(key)
                        );
                    }
                    for kind in [1, 5, 6, 7, 8, 9, 10, 11] {
                        assert_eq!(
                            tx.inner
                                .get(tx.table, &identifier_index::prefix(kind, &[8; 12]))?,
                            Some(b"live".to_vec())
                        );
                    }
                    if let Some(resume) = tx.inner.get(tx.table, &marker)? {
                        assert!(resume > previous, "batch {batch} did not advance");
                        if let Some(next) = expected.first() {
                            assert!(&resume[1..] <= next.as_slice());
                        }
                        previous = resume;
                    }
                    Ok(())
                })
                .unwrap();
            if !progress {
                assert!(expected.is_empty());
                return;
            }
        }
        panic!("cleanup did not terminate");
    }

    #[test]
    fn malformed_cleanup_continuations_cannot_delete_other_namespaces() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let id = [7; 12];
        let marker = identifier_index::prefix(2, &id);
        let other = identifier_index::prefix(1, &[8; 12]);
        let malformed = [
            vec![1],
            vec![2, 1],
            [vec![INDEX_ONLY], identifier_index::prefix(1, &id)].concat(),
            [
                vec![INDEX_ONLY],
                identifier_index::prefix(RECORD_GENERATION_KIND, &id),
            ]
            .concat(),
            [vec![1], other.clone()].concat(),
            [vec![1], identifier_index::prefix(2, &id)].concat(),
        ];
        for resume in malformed {
            store
                .transaction(&mut worker, |tx| {
                    tx.inner.put(tx.table, &marker, &resume)?;
                    tx.inner.put(tx.table, &other, b"live")?;
                    Ok(())
                })
                .unwrap();
            assert_eq!(store.reclaim_batch(&mut worker).unwrap_err().code, 1);
            store
                .transaction(&mut worker, |tx| {
                    assert_eq!(tx.inner.get(tx.table, &marker)?, Some(resume.clone()));
                    assert_eq!(tx.inner.get(tx.table, &other)?, Some(b"live".to_vec()));
                    Ok(())
                })
                .unwrap();
        }
    }
}
