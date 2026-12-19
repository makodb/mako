use crate::codec::{MAX_DEPTH, ROOT};
use crate::database::Root;
use crate::{Database, Error, Id, Kind, Read, Record, Result};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

// Bound bookkeeping independently of record payload size. Exceeding the budget
// is an execution error, never a clean integrity result or a corruption report.
const MAX_REFERENCES: usize = 262_144;
const SCAN_BATCH: usize = 64;

impl Database {
    /// Verify live object ownership and key order in the caller's transaction.
    /// Record validation and comparison use the SQL frontend's schema rules.
    /// Returns the first structural defect. Retired generations can be partly
    /// reclaimed and are checked for ownership, not for live-tree consistency.
    pub fn integrity_check<S: Read>(
        &self,
        store: &mut S,
        trees: &[(i64, Kind)],
        mut compare: impl FnMut(i64, &[u8], &[u8]) -> Result<Ordering, S::Error>,
        mut validate: impl FnMut(i64, &Record) -> Result<(), S::Error>,
    ) -> Result<(), S::Error> {
        self.journal_policy(store)?;
        let allocation = self.allocation(store)?;
        let page_size = self.page_size(store)?.unwrap_or(4096);
        let next = self.next_id(store)?;
        let mut check = Check::default();
        let mut live = BTreeMap::new();
        let mut live_bytes = BTreeMap::new();
        let mut used = 0u32;
        for &(id, kind) in trees {
            if id < 1 || id >= next || live.contains_key(&id) {
                return Err(Error::Corrupt("schema tree identity"));
            }
            let tree = self.tree(id);
            let root = match tree.load(store) {
                Err(Error::MissingTree) => return Err(Error::Corrupt("missing schema tree")),
                other => other?,
            };
            if root.kind != kind || (id == 1 && kind != Kind::Table) {
                return Err(Error::Corrupt("schema tree kind"));
            }
            used = used
                .checked_add(
                    crate::capacity::pages::<S::Error>(root.bytes, page_size)
                        .map_err(|_| Error::Corrupt("tree allocation size"))?,
                )
                .ok_or(Error::Corrupt("live allocation overflow"))?;
            live_bytes.insert((id, root.generation), (root.bytes, 0u64));
            check.reference()?;
            check.identity(root.generation)?;
            check.expect(tree.metadata())?;
            check.node(
                store,
                &root,
                ROOT,
                0,
                &mut None,
                &mut None,
                &mut compare,
                &mut validate,
            )?;
            live.insert(id, root.generation);
        }
        if !live.contains_key(&1) {
            return Err(Error::Corrupt("missing catalog tree"));
        }

        let mut retired = BTreeSet::new();
        let gc_prefix = self.prefix(3);
        scan(store, &gc_prefix, &mut check, |check, key, value| {
            let (id, generation) = generation(&key[gc_prefix.len()..])?;
            if !value.is_empty() || id >= next || live.get(&id) == Some(&generation) {
                return Err(Error::Corrupt("GC generation ownership"));
            }
            check.reference()?;
            check.identity(generation)?;
            retired.insert((id, generation));
            Ok(())
        })?;

        let prefix = self.scope_prefix();
        scan(store, &prefix, &mut check, |check, key, value| {
            let suffix = &key[prefix.len()..];
            match suffix.first() {
                Some(0) => match suffix.get(1..) {
                    Some([0]) | Some([1]) | Some([3]) => Ok(()), // Decoded above in this view.
                    Some([2, _, _, _, _]) if value.len() == 8 => Ok(()),
                    _ => Err(Error::Corrupt("database control object")),
                },
                Some(1) => check.consume(key),
                Some(2) => {
                    if suffix.len() < 41 || !crate::payload::valid_object_key(&suffix[41..]) {
                        return Err(Error::Corrupt("tree object key"));
                    }
                    let owner = generation(&suffix[1..41])?;
                    if retired.contains(&owner) {
                        if suffix[41] != 0 && suffix[42..74] == ROOT {
                            return Err(Error::Corrupt("retired record identity"));
                        }
                        Ok(())
                    } else {
                        let (_, observed) = live_bytes
                            .get_mut(&owner)
                            .ok_or(Error::Corrupt("live allocation owner"))?;
                        *observed = observed
                            .checked_add(value.len() as u64)
                            .ok_or(Error::Corrupt("live tree byte overflow"))?;
                        check.consume(key)
                    }
                }
                Some(3) => Ok(()), // Every job was validated by the first scan.
                _ => Err(Error::Corrupt("unknown SQL object")),
            }
        })?;
        if !check.objects.is_empty() {
            return Err(Error::Corrupt("referenced object absent from scan"));
        }
        if used != allocation.used
            || live_bytes
                .values()
                .any(|(saved, observed)| saved != observed)
        {
            return Err(Error::Corrupt("live allocation ledger mismatch"));
        }
        Ok(())
    }

    /// Verify only the supplied live trees in the caller's transaction.
    /// Check their records, ordering, reachable objects and byte accounting.
    /// Other trees, retired generations and the global allocation ledger are
    /// outside this check; use `integrity_check` for complete catalog ownership.
    pub fn integrity_check_selected<S: Read>(
        &self,
        store: &mut S,
        trees: &[(i64, Kind)],
        mut compare: impl FnMut(i64, &[u8], &[u8]) -> Result<Ordering, S::Error>,
        mut validate: impl FnMut(i64, &Record) -> Result<(), S::Error>,
    ) -> Result<(), S::Error> {
        self.journal_policy(store)?;
        let next = self.next_id(store)?;
        let mut check = Check::default();
        let mut selected = BTreeSet::new();
        for &(id, kind) in trees {
            if id < 1 || id >= next || !selected.insert(id) {
                return Err(Error::Corrupt("schema tree identity"));
            }
            let root = match self.tree(id).load(store) {
                Err(Error::MissingTree) => return Err(Error::Corrupt("missing schema tree")),
                other => other?,
            };
            if root.kind != kind || (id == 1 && kind != Kind::Table) {
                return Err(Error::Corrupt("schema tree kind"));
            }
            let mut retired_key = self.prefix(3);
            retired_key.extend(id.to_be_bytes());
            retired_key.extend(root.generation);
            if store.get(&retired_key).map_err(Error::Backend)?.is_some() {
                return Err(Error::Corrupt("GC generation ownership"));
            }
            check.reference()?;
            check.identity(root.generation)?;
            check.node(
                store,
                &root,
                ROOT,
                0,
                &mut None,
                &mut None,
                &mut compare,
                &mut validate,
            )?;
            let prefix = root.prefix();
            let mut observed_bytes = 0u64;
            scan(store, &prefix, &mut check, |check, key, value| {
                let suffix = &key[prefix.len()..];
                if !crate::payload::valid_object_key(suffix) {
                    return Err(Error::Corrupt("tree object key"));
                }
                observed_bytes = observed_bytes
                    .checked_add(value.len() as u64)
                    .ok_or(Error::Corrupt("live tree byte overflow"))?;
                check.consume(key)
            })?;
            if !check.objects.is_empty() {
                return Err(Error::Corrupt("referenced object absent from scan"));
            }
            if observed_bytes != root.bytes {
                return Err(Error::Corrupt("live tree byte count mismatch"));
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Check {
    references: usize,
    identities: BTreeSet<Id>,
    objects: BTreeSet<Vec<u8>>,
}
impl Check {
    // In-order traversal validates separators against both subtrees with one
    // previous key. A global identity set rejects cycles and shared children
    // before recursion; MAX_DEPTH also bounds malformed acyclic trees.
    #[allow(clippy::too_many_arguments)]
    fn node<S: Read>(
        &mut self,
        store: &mut S,
        root: &Root,
        id: Id,
        depth: usize,
        leaf_depth: &mut Option<usize>,
        previous: &mut Option<Vec<u8>>,
        compare: &mut impl FnMut(i64, &[u8], &[u8]) -> Result<Ordering, S::Error>,
        validate: &mut impl FnMut(i64, &Record) -> Result<(), S::Error>,
    ) -> Result<(), S::Error> {
        if depth >= MAX_DEPTH {
            return Err(Error::Corrupt("tree depth"));
        }
        if id != ROOT {
            self.identity(id)?;
        }
        self.expect(root.object(0, id))?;
        let node = root.node(store, id)?;
        if node.leaf() {
            if leaf_depth.is_some_and(|expected| expected != depth) {
                return Err(Error::Corrupt("unequal leaf depth"));
            }
            *leaf_depth = Some(depth);
        }
        for i in 0..=node.entries.len() {
            if !node.leaf() {
                self.node(
                    store,
                    root,
                    node.children[i],
                    depth + 1,
                    leaf_depth,
                    previous,
                    compare,
                    validate,
                )?;
            }
            let Some(entry) = node.entries.get(i) else {
                break;
            };
            self.identity(entry.id)?;
            let record = root.record_objects(store, entry, |key| self.expect(key))?;
            validate(root.tree.id(), &record)?;
            if let Some(prev) = previous {
                if !compare(root.tree.id(), prev, &record.key)?.is_lt() {
                    return Err(Error::Corrupt("tree key order"));
                }
            }
            *previous = Some(record.key);
        }
        Ok(())
    }
    fn identity<E>(&mut self, id: Id) -> Result<(), E> {
        self.reference()?;
        if !self.identities.insert(id) {
            return Err(Error::Corrupt("duplicate object identity"));
        }
        Ok(())
    }
    fn expect<E>(&mut self, key: Vec<u8>) -> Result<(), E> {
        self.reference()?;
        if !self.objects.insert(key) {
            return Err(Error::Corrupt("duplicate object reference"));
        }
        Ok(())
    }
    fn consume<E>(&mut self, key: &[u8]) -> Result<(), E> {
        if !self.objects.remove(key) {
            return Err(Error::Corrupt("unreachable SQL object"));
        }
        Ok(())
    }
    fn reference<E>(&mut self) -> Result<(), E> {
        if self.references == MAX_REFERENCES {
            return Err(Error::Limit("integrity check references"));
        }
        self.references += 1;
        Ok(())
    }
}

fn generation<E>(bytes: &[u8]) -> Result<(i64, Id), E> {
    if bytes.len() != 40 {
        return Err(Error::Corrupt("generation key length"));
    }
    let id = i64::from_be_bytes(bytes[..8].try_into().expect("checked length"));
    let generation: Id = bytes[8..].try_into().expect("checked length");
    if id < 1 || generation == ROOT {
        return Err(Error::Corrupt("generation identity"));
    }
    Ok((id, generation))
}

fn scan<S: Read>(
    store: &mut S,
    prefix: &[u8],
    check: &mut Check,
    mut visit: impl FnMut(&mut Check, &[u8], &[u8]) -> Result<(), S::Error>,
) -> Result<(), S::Error> {
    let mut after: Option<Vec<u8>> = None;
    loop {
        // A provider may certify the entire requested interval even when
        // returning one page. Use the next page's last expected object to
        // bound that work. Resume from the actual last key so extra objects
        // and byte-limited batches cannot leave gaps. Always scan the tail.
        let through = check
            .objects
            .iter()
            .nth(SCAN_BATCH - 1)
            .filter(|key| key.starts_with(prefix))
            .map(Vec::as_slice);
        if through
            .zip(after.as_deref())
            .is_some_and(|(end, start)| end <= start)
        {
            return Err(Error::Corrupt("referenced object absent from scan"));
        }
        let rows = store
            .scan_prefix_batch(prefix, after.as_deref(), through)
            .map_err(Error::Backend)?;
        if rows.len() > SCAN_BATCH {
            return Err(Error::Corrupt("oversized prefix scan"));
        }
        if let (Some(end), Some((key, _))) = (through, rows.last()) {
            if key.as_slice() > end {
                return Err(Error::Corrupt("invalid prefix scan"));
            }
        }
        for (key, value) in &rows {
            if !key.starts_with(prefix) || after.as_ref().is_some_and(|after| key <= after) {
                return Err(Error::Corrupt("invalid prefix scan"));
            }
            visit(check, key, value)?;
            after = Some(key.clone());
        }
        if rows.is_empty() {
            return Ok(());
        }
    }
}
