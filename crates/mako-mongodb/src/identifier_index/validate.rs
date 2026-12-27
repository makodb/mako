//! Verify a complete ordered index against the records it references.
//! A traversal retains only the search path, the preceding comparison key
//! and the keys for one source document, even for a large collection.
use super::*;
use crate::{read_metadata::check_deadline, validate::Request};

#[derive(Default)]
struct SecondaryKeys {
    locator: Vec<u8>,
    keys: Vec<Vec<u8>>,
}

impl Tree<'_, '_> {
    pub(crate) fn validate_metadata(&mut self, ready: bool) -> Result<()> {
        let root = self.root()?.ok_or_else(invalid)?;
        if root.ready != ready || (ready && root.after.is_some()) {
            return Err(invalid());
        }
        if self.pattern.is_some() {
            self.multikey_paths()?;
        }
        Ok(())
    }

    fn validate_entry(
        &mut self,
        entry: &Entry,
        records: &[u8],
        cache: &mut SecondaryKeys,
    ) -> Result<Vec<u8>> {
        let key = if let Some(ordinal) = entry.ordinal {
            if cache.locator != entry.record {
                let record = self.record(entry)?;
                if !record.starts_with(records) || entry.record[1..13] != records[1..13] {
                    return Err(invalid());
                }
                // The reverse locator alone cannot establish ownership. A
                // stale alias would otherwise let one row hide a missing key.
                let mut forward = record.clone();
                forward[0] = crate::storage::RECORD_LOCATOR_ID_KIND;
                if self.get(&forward)?.as_deref() != Some(&entry.record[13..25]) {
                    return Err(invalid());
                }
                let bytes = self.get(&record)?.ok_or_else(invalid)?;
                let document = crate::codec::decode(&bytes).map_err(|_| invalid())?;
                let pattern = self.pattern.as_ref().ok_or_else(invalid)?;
                cache.keys = pattern.keys(&document)?.into_iter().collect();
                cache.locator.clone_from(&entry.record);
            }
            let mut key = cache
                .keys
                .get(ordinal as usize)
                .ok_or_else(invalid)?
                .clone();
            self.append_locator(&mut key, entry)?;
            key
        } else {
            if !entry.record.starts_with(records) {
                return Err(invalid());
            }
            let bytes = self.get(&entry.record)?.ok_or_else(invalid)?;
            let document = crate::codec::decode(&bytes).map_err(|_| invalid())?;
            self.ordered_entry_key(entry, &document)?
        };
        if entry.complete != (key.len() <= PREFIX) || entry.prefix != key[..key.len().min(PREFIX)] {
            return Err(invalid());
        }
        Ok(key)
    }

    fn physical_count(&mut self, kind: u8, request: &Request<'_>) -> Result<usize> {
        let begin = self.key(kind, None);
        let end = crate::storage::prefix_successor(&begin);
        let mut count = 0;
        let mut failure = None;
        self.transaction
            .visit_read_only(self.table, &begin, Some(&end), false, |key, _| {
                if let Err(error) = check_deadline(request.deadline) {
                    failure = Some(error);
                    return false;
                }
                if kind == NODE_KIND && key == begin {
                    return true;
                }
                if key.len() != begin.len() + 12 {
                    failure = Some(invalid());
                    return false;
                }
                count += 1;
                true
            })?;
        match failure {
            Some(error) => Err(error),
            None => Ok(count),
        }
    }

    pub(crate) fn validate_index(
        &mut self,
        records: &[u8],
        unique: bool,
        request: &Request<'_>,
    ) -> Result<usize> {
        let root = self
            .root()?
            .filter(|root| root.ready && root.after.is_none())
            .ok_or_else(invalid)?;
        let mut stack = Vec::new();
        let mut current = root.id;
        let mut previous: Option<Vec<u8>> = None;
        let mut cache = SecondaryKeys::default();
        let mut count = 0usize;
        loop {
            while current != NIL {
                check_deadline(request.deadline)?;
                let node = self.node(current)?;
                let left = self.node(node.left)?.height;
                let right = self.node(node.right)?.height;
                // Heights decrease on every edge, excluding cycles.
                if left.abs_diff(right) > 1 || node.height != 1 + left.max(right) {
                    return Err(invalid());
                }
                stack.push((current, node.right));
                current = node.left;
            }
            let Some((id, right)) = stack.pop() else {
                break;
            };
            let entry = self.entry(id)?;
            let mut key = self.validate_entry(&entry, records, &mut cache)?;
            // A unique secondary index compares only the logical key. Other
            // secondary indexes use the locator suffix to break ties.
            if unique && entry.ordinal.is_some() {
                key.truncate(entry.logical(&key)?.len());
            }
            if previous.as_ref().is_some_and(|prior| prior >= &key) {
                return Err(invalid());
            }
            previous = Some(key);
            count += 1;
            current = right;
        }
        if request.full
            && (self.physical_count(NODE_KIND, request)? != count
                || self.physical_count(ENTRY_KIND, request)? != count)
        {
            return Err(invalid());
        }
        Ok(count)
    }
}
