use mako_sql_storage::{
    decode_rowid, rowid_key, Database, Error, Id, Kind, Read, Record, Result, Rows, Seek, Tree,
    Write,
};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

type Image = BTreeMap<Vec<u8>, Vec<u8>>;
#[derive(Clone, Default)]
struct Memory {
    rows: Image,
    marks: Vec<(u64, Image)>,
    mark_id: u64,
    object_id: u64,
    writes: Vec<Vec<u8>>,
    reads: BTreeSet<Vec<u8>>,
    failure: Option<usize>,
    rollback_failure: bool,
    release_failures: usize,
    maximum_pages: Option<u32>,
}
impl Memory {
    fn write(&mut self, key: &[u8]) -> std::result::Result<(), &'static str> {
        if let Some(remaining) = &mut self.failure {
            *remaining -= 1;
            if *remaining == 0 {
                self.failure = None;
                return Err("injected write failure");
            }
        }
        self.writes.push(key.to_vec());
        Ok(())
    }
    fn clear_trace(&mut self) {
        self.writes.clear();
        self.reads.clear();
    }
}
impl Read for Memory {
    type Error = &'static str;
    fn get(&mut self, key: &[u8]) -> std::result::Result<Option<Vec<u8>>, Self::Error> {
        self.reads.insert(key.to_vec());
        Ok(self.rows.get(key).cloned())
    }
    fn scan_prefix_after(
        &mut self,
        prefix: &[u8],
        after: Option<&[u8]>,
        limit: usize,
    ) -> std::result::Result<Rows, Self::Error> {
        Ok(self
            .rows
            .range(prefix.to_vec()..)
            .take_while(|(key, _)| key.starts_with(prefix))
            .filter(|(key, _)| after.is_none_or(|after| key.as_slice() > after))
            .take(limit)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect())
    }
}
impl Write for Memory {
    type Mark = u64;
    fn maximum_pages(&self) -> u32 {
        self.maximum_pages
            .unwrap_or(mako_sql_storage::MAX_PAGE_COUNT)
    }
    fn put(&mut self, key: &[u8], value: &[u8]) -> std::result::Result<(), Self::Error> {
        self.write(key)?;
        self.rows.insert(key.to_vec(), value.to_vec());
        Ok(())
    }
    fn delete(&mut self, key: &[u8]) -> std::result::Result<(), Self::Error> {
        self.write(key)?;
        self.rows.remove(key);
        Ok(())
    }
    fn allocate_id(&mut self) -> std::result::Result<Id, Self::Error> {
        self.object_id += 1;
        let mut id = [0; 32];
        id[24..].copy_from_slice(&self.object_id.to_be_bytes());
        Ok(id)
    }
    fn savepoint(&mut self) -> std::result::Result<Self::Mark, Self::Error> {
        self.mark_id += 1;
        self.marks.push((self.mark_id, self.rows.clone()));
        Ok(self.mark_id)
    }
    fn rollback_to(&mut self, mark: Self::Mark) -> std::result::Result<(), Self::Error> {
        if self.rollback_failure {
            return Err("injected rollback failure");
        }
        let i = self
            .marks
            .iter()
            .position(|(id, _)| *id == mark)
            .ok_or("missing mark")?;
        self.rows = self.marks[i].1.clone();
        self.marks.truncate(i + 1);
        Ok(())
    }
    fn release(&mut self, mark: Self::Mark) -> std::result::Result<(), Self::Error> {
        if self.release_failures > 0 {
            self.release_failures -= 1;
            return Err("injected release failure");
        }
        let i = self
            .marks
            .iter()
            .position(|(id, _)| *id == mark)
            .ok_or("missing mark")?;
        self.marks.truncate(i);
        Ok(())
    }
}
fn compare(a: &[u8], b: &[u8]) -> Result<Ordering, &'static str> {
    Ok(a.cmp(b))
}
fn setup() -> (Memory, Database, Tree) {
    let mut s = Memory::default();
    let db = Database::new([1; 16]);
    db.initialize(&mut s).unwrap();
    let tree = db.create_tree(&mut s, Kind::Index).unwrap();
    (s, db, tree)
}
fn insert(s: &mut Memory, tree: Tree, n: i64) {
    tree.put(s, &rowid_key(n), &n.to_le_bytes(), compare)
        .unwrap();
}
fn random(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

#[test]
fn record_stream_visits_internal_records_in_stored_order() {
    for reverse in [false, true] {
        let (mut store, _, tree) = setup();
        let mut empty = mako_sql_storage::RecordStream::default();
        assert_eq!(empty.next(&tree, &mut store).unwrap(), None);
        let mut expected = Vec::new();
        for n in 0i64..600 {
            let key = rowid_key(n).to_vec();
            let value = vec![(n % 256) as u8; if n % 37 == 0 { 5000 } else { 7 }];
            tree.put(&mut store, &key, &value, |a, b| {
                Ok(if reverse { b.cmp(a) } else { a.cmp(b) })
            })
            .unwrap();
            expected.push(Record { key, value });
        }
        if reverse {
            expected.reverse();
        }
        let mut stream = mako_sql_storage::RecordStream::default();
        for record in expected {
            assert_eq!(stream.next(&tree, &mut store).unwrap(), Some(record));
        }
        assert_eq!(stream.next(&tree, &mut store).unwrap(), None);
        assert_eq!(stream.next(&tree, &mut store).unwrap(), None);
    }
}

// Independent parser/invariant checker. It deliberately does not use production
// Node::decode: checks occupancy, global references, depth, complete ordering,
// reachability and separate-record ownership against the logical map oracle.
fn validate(s: &Memory, tree: Tree, expected: &Image) -> usize {
    let mut prefix = b"MKSQL\x01".to_vec();
    prefix.extend([1; 16]);
    prefix.push(1);
    prefix.extend(tree.id().to_be_bytes());
    let metadata = &s.rows[&prefix];
    assert_eq!(metadata.len(), 42);
    assert!(matches!(metadata[0], 2 | 3));
    prefix[22] = 2;
    prefix.extend_from_slice(&metadata[2..34]);
    let charged = u64::from_be_bytes(metadata[34..].try_into().unwrap());
    let observed: u64 = s
        .rows
        .iter()
        .filter(|(key, _)| key.starts_with(&prefix))
        .map(|(_, value)| value.len() as u64)
        .sum();
    assert_eq!(
        charged, observed,
        "tree byte ledger must match its encoded live objects"
    );
    let mut visited = BTreeSet::new();
    let mut object_keys = BTreeSet::new();
    let mut records = Image::new();
    let mut leaf_depth = None;
    struct Check<'a> {
        s: &'a Memory,
        prefix: &'a [u8],
        visited: &'a mut BTreeSet<Id>,
        objects: &'a mut BTreeSet<Vec<u8>>,
        records: &'a mut Image,
        leaf_depth: &'a mut Option<usize>,
    }
    fn payload(
        s: &Memory,
        prefix: &[u8],
        tag: u8,
        id: Id,
        objects: &mut BTreeSet<Vec<u8>>,
    ) -> Vec<u8> {
        let mut key = prefix.to_vec();
        key.push(tag);
        key.extend(id);
        if let Some(value) = s.rows.get(&key) {
            assert!(objects.insert(key));
            return value.clone();
        }
        key[prefix.len()] += 2;
        assert!(objects.insert(key.clone()));
        let descriptor = &s.rows[&key];
        assert_eq!(descriptor.len(), 9);
        assert_eq!(descriptor[0], 1);
        let length = u64::from_be_bytes(descriptor[1..].try_into().unwrap()) as usize;
        assert!(length > 65536 && length <= 1_000_000_000);
        let mut value = Vec::new();
        let mut index = 0u32;
        while value.len() < length {
            let mut chunk_key = key.clone();
            chunk_key.extend(index.to_be_bytes());
            assert!(objects.insert(chunk_key.clone()));
            let part = &s.rows[&chunk_key];
            assert_eq!(part.len(), (length - value.len()).min(65536));
            value.extend_from_slice(part);
            index += 1;
        }
        value
    }
    fn walk(
        c: &mut Check<'_>,
        id: Id,
        depth: usize,
        lower: Option<Vec<u8>>,
        upper: Option<Vec<u8>>,
    ) {
        assert!(c.visited.insert(id), "duplicate node");
        assert!(depth < 64);
        let object = |tag: u8, id: Id| {
            let mut k = c.prefix.to_vec();
            k.push(tag);
            k.extend(id);
            k
        };
        let node_key = object(0, id);
        assert!(c.objects.insert(node_key.clone()));
        let raw = &c.s.rows[&node_key];
        assert_eq!(raw[0], 1);
        assert!(raw[1] < 2);
        let count = usize::from(raw[2]);
        assert!(count <= 15);
        assert!(if depth == 0 {
            count > 0 || raw[1] == 1
        } else {
            count >= 7
        });
        let mut at = 3;
        let mut keys = Vec::new();
        for _ in 0..count {
            let id: Id = raw[at..at + 32].try_into().unwrap();
            at += 32;
            assert_ne!(id, [0; 32]);
            let len = raw[at];
            at += 1;
            let key = if len == 255 {
                payload(c.s, c.prefix, 1, id, c.objects)
            } else {
                assert!(len <= 64);
                let k = raw[at..at + usize::from(len)].to_vec();
                at += usize::from(len);
                k
            };
            assert!(lower.as_ref().is_none_or(|lo| lo < &key));
            assert!(upper.as_ref().is_none_or(|hi| &key < hi));
            if let Some(previous) = keys.last() {
                assert!(previous < &key);
            }
            let value = payload(c.s, c.prefix, 2, id, c.objects);
            assert!(c.records.insert(key.clone(), value).is_none());
            keys.push(key);
        }
        if raw[1] == 1 {
            assert_eq!(at, raw.len());
            if let Some(expected) = c.leaf_depth {
                assert_eq!(*expected, depth);
            } else {
                *c.leaf_depth = Some(depth);
            }
        } else {
            let ids: Vec<Id> = raw[at..]
                .chunks_exact(32)
                .map(|v| v.try_into().unwrap())
                .collect();
            assert_eq!(ids.len(), count + 1);
            assert_eq!(at + ids.len() * 32, raw.len());
            for (i, child) in ids.into_iter().enumerate() {
                walk(
                    c,
                    child,
                    depth + 1,
                    if i == 0 {
                        lower.clone()
                    } else {
                        Some(keys[i - 1].clone())
                    },
                    if i == count {
                        upper.clone()
                    } else {
                        Some(keys[i].clone())
                    },
                );
            }
        }
    }
    walk(
        &mut Check {
            s,
            prefix: &prefix,
            visited: &mut visited,
            objects: &mut object_keys,
            records: &mut records,
            leaf_depth: &mut leaf_depth,
        },
        [0; 32],
        0,
        None,
        None,
    );
    assert_eq!(&records, expected);
    assert_eq!(
        s.rows
            .keys()
            .filter(|k| k.starts_with(&prefix))
            .cloned()
            .collect::<BTreeSet<_>>(),
        object_keys,
        "unreachable object"
    );
    leaf_depth.unwrap()
}

#[test]
fn randomized_mutations_match_map_and_preserve_tree_structure() {
    for seed in [1, 491, 99277] {
        let (mut s, _, tree) = setup();
        let mut expected = Image::new();
        let mut rng = seed;
        for step in 0u32..2500 {
            let key = rowid_key((random(&mut rng) % 700) as i64 - 350).to_vec();
            if random(&mut rng).is_multiple_of(3) {
                assert_eq!(
                    tree.delete(&mut s, &key, compare).unwrap(),
                    expected.remove(&key).is_some()
                );
            } else {
                let value = step.to_le_bytes().to_vec();
                assert_eq!(
                    tree.put(&mut s, &key, &value, compare).unwrap(),
                    expected.insert(key.clone(), value).is_none()
                );
            }
            validate(&s, tree, &expected);
            assert_eq!(tree.count(&mut s).unwrap(), expected.len() as u64);
            for op in [Seek::Ge, Seek::Gt, Seek::Le, Seek::Lt] {
                let pred = |k: &&Vec<u8>| match op {
                    Seek::Ge => **k >= key,
                    Seek::Gt => **k > key,
                    Seek::Le => **k <= key,
                    Seek::Lt => **k < key,
                };
                let item = if matches!(op, Seek::Le | Seek::Lt) {
                    expected.iter().rev().find(|(k, _)| pred(k))
                } else {
                    expected.iter().find(|(k, _)| pred(k))
                };
                assert_eq!(
                    tree.seek(&mut s, &key, op, compare).unwrap(),
                    item.map(|(k, v)| Record {
                        key: k.clone(),
                        value: v.clone()
                    })
                );
            }
        }
    }
}

#[test]
fn split_borrow_merge_and_root_shrink_in_both_directions() {
    for reverse in [false, true] {
        let (mut s, _, tree) = setup();
        let mut expected = Image::new();
        for n in 0i64..1100 {
            insert(&mut s, tree, n);
            expected.insert(rowid_key(n).to_vec(), n.to_le_bytes().to_vec());
        }
        assert!(validate(&s, tree, &expected) >= 2);
        for i in 0i64..1100 {
            let n = if reverse { 1099 - i } else { i };
            let key = rowid_key(n);
            assert!(tree.delete(&mut s, &key, compare).unwrap());
            expected.remove(key.as_slice());
            validate(&s, tree, &expected);
        }
        assert!(tree.first(&mut s).unwrap().is_none());
        assert!(tree.last(&mut s).unwrap().is_none());
        assert_eq!(validate(&s, tree, &expected), 0);
    }
}

#[test]
fn signed_rowids_binary_keys_and_long_index_values_keep_physical_keys_short() {
    let values = [i64::MIN, i64::MIN + 1, -1, 0, 1, i64::MAX - 1, i64::MAX];
    let encoded = values.map(rowid_key);
    assert!(encoded.windows(2).all(|w| w[0] < w[1]));
    for (value, key) in values.into_iter().zip(encoded) {
        assert_eq!(decode_rowid::<&str>(&key).unwrap(), value);
    }
    assert!(decode_rowid::<&str>(&[0; 7]).is_err());
    let (mut s, _, tree) = setup();
    let mut expected = Image::new();
    for key in [
        vec![],
        vec![0],
        vec![0, 255],
        vec![255; 64],
        vec![255; 65],
        vec![255; 4096],
    ] {
        tree.put(&mut s, &key, &key, compare).unwrap();
        expected.insert(key.clone(), key);
    }
    validate(&s, tree, &expected);
    assert!(s.rows.keys().all(|key| key.len() <= 96));
}

#[test]
fn custom_comparison_replacement_and_prefix_seeks_cross_internal_nodes() {
    let (mut s, _, tree) = setup();
    let fold = |a: &[u8], b: &[u8]| Ok(a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()));
    for n in 0..120 {
        let key = format!("Group{:02}/item{n:03}", n / 10);
        tree.put(&mut s, key.as_bytes(), &[n as u8], fold).unwrap();
    }
    assert!(!tree
        .put(&mut s, b"GROUP00/ITEM000", b"replaced", fold)
        .unwrap());
    assert_eq!(tree.count(&mut s).unwrap(), 120);
    assert_eq!(tree.first(&mut s).unwrap().unwrap().key, b"GROUP00/ITEM000");
    let prefix = |a: &[u8], b: &[u8]| {
        Ok(a[..a.len().min(b.len())]
            .to_ascii_lowercase()
            .cmp(&b.to_ascii_lowercase()))
    };
    assert_eq!(
        tree.seek(&mut s, b"GROUP06/", Seek::Ge, prefix)
            .unwrap()
            .unwrap()
            .key,
        b"Group06/item060"
    );
    assert_eq!(
        tree.seek(&mut s, b"GROUP06/", Seek::Le, prefix)
            .unwrap()
            .unwrap()
            .key,
        b"Group06/item069"
    );
    assert_eq!(
        tree.seek(&mut s, b"GROUP06/", Seek::Gt, prefix)
            .unwrap()
            .unwrap()
            .key,
        b"Group07/item070"
    );
    assert_eq!(
        tree.seek(&mut s, b"GROUP06/", Seek::Lt, prefix)
            .unwrap()
            .unwrap()
            .key,
        b"Group05/item059"
    );
}

#[test]
fn comparator_equal_replacement_moves_between_inline_and_external_key_storage() {
    let (mut s, _, tree) = setup();
    let first = |a: &[u8], b: &[u8]| Ok(a.first().cmp(&b.first()));
    for key in [vec![7], vec![7; 90], vec![7; 120], vec![7, 8]] {
        tree.put(&mut s, &key, b"value", first).unwrap();
        assert_eq!(tree.first(&mut s).unwrap().unwrap().key, key);
    }
    assert_eq!(tree.count(&mut s).unwrap(), 1);
    assert!(tree.delete(&mut s, &[7], first).unwrap());
    validate(&s, tree, &Image::new());
}

#[test]
fn fresh_direct_payloads_skip_old_object_reads_and_preserve_accounting() {
    for (key_len, value_len) in [(8, 0), (65, 65_536)] {
        let (mut s, _, tree) = setup();
        let key = vec![7; key_len];
        let value = vec![8; value_len];
        let mark = s.savepoint().unwrap();
        s.clear_trace();
        assert!(tree.put(&mut s, &key, &value, compare).unwrap());
        assert!(!s.reads.iter().any(|k| k.len() >= 96 && k[63] != 0));
        let first_id = s.object_id;
        validate(&s, tree, &Image::from([(key.clone(), value.clone())]));
        s.rollback_to(mark).unwrap();
        s.release(mark).unwrap();
        validate(&s, tree, &Image::new());
        assert!(tree.put(&mut s, &key, &value, compare).unwrap());
        assert!(s.object_id > first_id);
        let chunked = vec![9; 65_537];
        assert!(!tree.put(&mut s, &key, &chunked, compare).unwrap());
        validate(&s, tree, &Image::from([(key.clone(), chunked)]));
        assert!(!tree.put(&mut s, &key, &value, compare).unwrap());
        validate(&s, tree, &Image::from([(key, value)]));
    }
}

#[test]
fn value_only_updates_do_not_write_nodes_or_read_sibling_values() {
    let (mut s, _, tree) = setup();
    for n in 0..300 {
        insert(&mut s, tree, n);
    }
    s.clear_trace();
    tree.put(&mut s, &rowid_key(91), b"changed", compare)
        .unwrap();
    assert_eq!(s.writes.len(), 2);
    assert_eq!(
        s.writes[0].len(),
        31,
        "only tree byte accounting precedes the payload"
    );
    let target = s.writes[1].clone();
    assert_eq!(target[63], 2);
    assert!(!s
        .reads
        .iter()
        .any(|k| k.len() == 96 && k[63] == 2 && *k != target));
    s.clear_trace();
    tree.put(&mut s, &rowid_key(92), b"another", compare)
        .unwrap();
    assert_eq!(s.writes.len(), 2);
    assert_eq!(s.writes[0].len(), 31);
    assert_ne!(s.writes[1], target);
}

#[test]
fn every_split_write_failure_restores_prior_transaction_effects() {
    let (mut base, db, tree) = setup();
    for n in 0..15 {
        insert(&mut base, tree, n);
    }
    db.write_cookie(&mut base, 9, 42).unwrap();
    let before = base.rows.clone();
    let mut success = base.clone();
    success.clear_trace();
    insert(&mut success, tree, 16);
    assert!(success.writes.len() >= 6);
    for nth in 1..=success.writes.len() {
        let mut s = base.clone();
        s.failure = Some(nth);
        assert!(tree.put(&mut s, &rowid_key(16), b"new", compare).is_err());
        assert_eq!(s.rows, before);
        assert!(s.marks.is_empty());
        assert_eq!(db.read_cookie(&mut s, 9).unwrap(), 42);
        let allocated = s.object_id;
        insert(&mut s, tree, 16);
        assert!(s.object_id > allocated);
    }
}

#[test]
fn every_delete_merge_write_failure_restores_the_complete_tree() {
    let (mut base, _, tree) = setup();
    for n in 0..16 {
        insert(&mut base, tree, n);
    }
    tree.delete(&mut base, &rowid_key(15), compare).unwrap();
    let before = base.rows.clone();
    let mut success = base.clone();
    success.clear_trace();
    tree.delete(&mut success, &rowid_key(0), compare).unwrap();
    assert!(success.writes.len() >= 6);
    for nth in 1..=success.writes.len() {
        let mut s = base.clone();
        s.failure = Some(nth);
        assert!(tree.delete(&mut s, &rowid_key(0), compare).is_err());
        assert_eq!(s.rows, before);
        assert!(s.marks.is_empty());
    }
}

#[test]
fn cleanup_errors_preserve_the_original_failure() {
    let (mut s, _, tree) = setup();
    s.failure = Some(1);
    s.rollback_failure = true;
    assert!(
        matches!(tree.put(&mut s, b"key", b"value", compare), Err(Error::Cleanup { operation, cleanup }) if *operation == Error::Backend("injected write failure") && *cleanup == Error::Backend("injected rollback failure"))
    );
}

#[test]
fn failed_release_restores_catalog_without_consuming_the_outer_mark() {
    let (mut s, db, tree) = setup();
    let outer = s.savepoint().unwrap();
    insert(&mut s, tree, 1);
    let before = s.rows.clone();
    s.release_failures = 1;
    assert_eq!(
        db.create_tree(&mut s, Kind::Index),
        Err(Error::Backend("injected release failure"))
    );
    assert_eq!(s.rows, before);
    assert_eq!(s.marks.len(), 1);
    s.rollback_to(outer).unwrap();
    s.release(outer).unwrap();
    assert_eq!(tree.count(&mut s).unwrap(), 0);
}

#[test]
fn failed_rollback_and_release_preserve_both_cleanup_failures() {
    let (mut s, _, tree) = setup();
    s.failure = Some(1);
    s.rollback_failure = true;
    s.release_failures = 1;
    assert_eq!(
        tree.put(&mut s, b"key", b"value", compare),
        Err(Error::Cleanup {
            operation: Box::new(Error::Cleanup {
                operation: Box::new(Error::Backend("injected write failure")),
                cleanup: Box::new(Error::Backend("injected rollback failure")),
            }),
            cleanup: Box::new(Error::Backend("injected release failure")),
        }),
    );
}

#[test]
fn schema_savepoints_restore_trees_cookies_and_allocator() {
    let (mut s, db, tree) = setup();
    insert(&mut s, tree, 1);
    let before = s.rows.clone();
    let mark = s.savepoint().unwrap();
    let created = db.create_tree(&mut s, Kind::Table).unwrap();
    db.write_cookie(&mut s, 7, 99).unwrap();
    tree.destroy(&mut s).unwrap();
    s.rollback_to(mark).unwrap();
    s.release(mark).unwrap();
    assert_eq!(s.rows, before);
    assert!(matches!(created.kind(&mut s), Err(Error::MissingTree)));
    assert_eq!(db.read_cookie(&mut s, 7).unwrap(), 0);
    let again = db.create_tree(&mut s, Kind::Table).unwrap();
    assert_eq!(created.id(), again.id());
}

#[test]
fn clear_and_drop_publish_new_generations_with_bounded_reclamation() {
    let (mut s, db, tree) = setup();
    for n in 0..100 {
        insert(&mut s, tree, n);
    }
    let mut old = s.clone();
    s.clear_trace();
    assert_eq!(tree.clear(&mut s).unwrap(), 100);
    assert_eq!(
        s.writes.len(),
        4,
        "replacement and retirement plus one free-space ledger write"
    );
    assert_eq!(tree.count(&mut s).unwrap(), 0);
    insert(&mut s, tree, 999);
    let mut batches = 0;
    loop {
        s.clear_trace();
        let done = db.collect(&mut s, 7).unwrap();
        assert!(s.writes.len() <= 8);
        batches += 1;
        if done {
            break;
        }
        assert!(batches < 100);
    }
    assert!(batches > 10);
    assert_eq!(tree.count(&mut old).unwrap(), 100);
    assert_eq!(
        decode_rowid::<&str>(&tree.first(&mut s).unwrap().unwrap().key).unwrap(),
        999
    );
    tree.destroy(&mut s).unwrap();
    assert!(matches!(tree.count(&mut s), Err(Error::MissingTree)));
    while !db.collect(&mut s, 7).unwrap() {}
    assert_eq!(db.catalog().count(&mut s).unwrap(), 0);
    assert!(db.catalog().destroy(&mut s).is_err());
    assert!(db.collect(&mut s, 0).is_err());
}

#[test]
fn namespace_isolation_and_initialization_refuse_partial_headers() {
    let (mut s, db, tree) = setup();
    insert(&mut s, tree, 1);
    let second = Database::new([2; 16]);
    second.initialize(&mut s).unwrap();
    assert_eq!(second.catalog().count(&mut s).unwrap(), 0);
    second.write_cookie(&mut s, 1, 42).unwrap();
    assert_eq!(db.read_cookie(&mut s, 1).unwrap(), 0);
    let before = s.rows.clone();
    db.initialize(&mut s).unwrap();
    assert_eq!(s.rows, before);
    let header = s
        .rows
        .keys()
        .find(|k| k.len() == 24 && k[6..22] == [1; 16] && k[22..] == [0, 0])
        .unwrap()
        .clone();
    s.rows.remove(&header);
    let corrupt = s.rows.clone();
    assert!(matches!(db.initialize(&mut s), Err(Error::Corrupt(_))));
    assert_eq!(s.rows, corrupt);
}

#[test]
fn malformed_nodes_missing_records_cycles_and_live_gc_are_rejected() {
    let (mut base, db, tree) = setup();
    for n in 0..40 {
        insert(&mut base, tree, n);
    }
    let root_key = base
        .rows
        .keys()
        .find(|k| {
            k.len() == 96
                && k[23..31] == tree.id().to_be_bytes()
                && k[63] == 0
                && k[64..] == [0; 32]
        })
        .unwrap()
        .clone();
    for raw in [
        vec![],
        vec![2, 1, 0],
        vec![1, 2, 0],
        vec![1, 1, 16],
        vec![1, 1, 0, 0],
    ] {
        let mut s = base.clone();
        s.rows.insert(root_key.clone(), raw);
        assert!(matches!(tree.count(&mut s), Err(Error::Corrupt(_))));
    }
    let mut s = base.clone();
    s.rows.remove(&root_key);
    assert!(matches!(tree.first(&mut s), Err(Error::Corrupt(_))));
    let mut s = base.clone();
    for key in s
        .rows
        .clone()
        .keys()
        .filter(|k| k.len() == 96 && k[63] == 2)
    {
        s.rows.remove(key);
    }
    assert!(matches!(tree.first(&mut s), Err(Error::Corrupt(_))));
    let mut s = base.clone();
    let raw = s.rows.get_mut(&root_key).unwrap();
    let len = raw.len();
    raw[len - 32..].fill(0);
    assert!(matches!(tree.count(&mut s), Err(Error::Corrupt(_))));
    let mut s = base;
    let mut job = root_key[..63].to_vec();
    job[22] = 3;
    s.rows.insert(job, vec![]);
    let before = s.rows.clone();
    assert!(matches!(db.collect(&mut s, 7), Err(Error::Corrupt(_))));
    assert_eq!(s.rows, before);
}

#[test]
fn catalog_and_reclamation_failures_restore_the_operation_savepoint() {
    let db = Database::new([1; 16]);
    for nth in 1..=4 {
        let mut s = Memory {
            failure: Some(nth),
            ..Memory::default()
        };
        assert!(db.initialize(&mut s).is_err());
        assert!(s.rows.is_empty());
        assert!(s.marks.is_empty());
        db.initialize(&mut s).unwrap();
    }
    type Operation = fn(&mut Memory, Database, Tree) -> Result<(), &'static str>;
    let operations: [Operation; 4] = [
        |s, db, _| db.create_tree(s, Kind::Index).map(|_| ()),
        |s, _, tree| tree.clear(s).map(|_| ()),
        |s, _, tree| tree.destroy(s),
        |s, db, _| db.collect(s, 7).map(|_| ()),
    ];
    let (mut base, db, tree) = setup();
    for n in 0..20 {
        insert(&mut base, tree, n);
    }
    tree.clear(&mut base).unwrap();
    insert(&mut base, tree, 25);
    let before = base.rows.clone();
    for operation in operations {
        let mut success = base.clone();
        success.clear_trace();
        operation(&mut success, db, tree).unwrap();
        assert!(!success.writes.is_empty());
        for nth in 1..=success.writes.len() {
            let mut s = base.clone();
            s.failure = Some(nth);
            assert!(operation(&mut s, db, tree).is_err());
            assert_eq!(s.rows, before);
            assert!(s.marks.is_empty());
        }
    }
}

#[test]
fn comparison_failure_after_private_split_restores_all_records() {
    let (mut base, _, tree) = setup();
    for n in 0..15 {
        insert(&mut base, tree, n);
    }
    let before = base.rows.clone();
    // Initial lookup compares 15 keys. The next comparison follows private
    // value allocation and a root split, so this is a partially executed write.
    let mut comparisons = 0;
    let error = tree.put(&mut base, &rowid_key(16), b"new", |a, b| {
        comparisons += 1;
        if comparisons == 16 {
            Err(Error::Backend("collation callback failed"))
        } else {
            compare(a, b)
        }
    });
    assert_eq!(error, Err(Error::Backend("collation callback failed")));
    assert_eq!(base.rows, before);
    assert!(base.marks.is_empty());
}

#[test]
fn malformed_node_bytes_never_panic_or_publish_changes() {
    let (mut base, _, tree) = setup();
    let root_key = base
        .rows
        .keys()
        .find(|k| k.len() == 96 && k[23..31] == tree.id().to_be_bytes() && k[63] == 0)
        .unwrap()
        .clone();
    let mut seed = 91245;
    for _ in 0..2000 {
        let len = (random(&mut seed) % 200) as usize;
        let bytes = (0..len).map(|_| random(&mut seed) as u8).collect();
        let mut s = base.clone();
        s.rows.insert(root_key.clone(), bytes);
        let before = s.rows.clone();
        let _ = tree.first(&mut s);
        let _ = tree.last(&mut s);
        let _ = tree.count(&mut s);
        if tree.put(&mut s, b"key", b"value", compare).is_err() {
            assert_eq!(s.rows, before);
        }
        assert!(s.marks.is_empty());
    }
    // Keep the original empty tree usable after the independent corrupt images.
    assert!(tree.first(&mut base).unwrap().is_none());
}

#[test]
fn rollback_policy_header_preserves_catalog_and_cookie_access() {
    let (mut s, db, tree) = setup();
    db.write_cookie(&mut s, 1, 42).unwrap();
    insert(&mut s, tree, 7);
    let mut header = db.scope_prefix();
    header.extend([0, 0]);
    assert_eq!(s.rows[&header], vec![5, 1, 0, 0, 0, 0, 0]);
    s.rows.insert(header, vec![5, 0, 0, 0, 0, 0, 0]);
    assert_eq!(db.read_cookie(&mut s, 1).unwrap(), 42);
    assert_eq!(tree.count(&mut s).unwrap(), 1);
    db.initialize(&mut s).unwrap();
}

#[test]
fn journal_policy_is_persistent_and_default_open_preserves_both_classes() {
    use mako_sql_storage::JournalPolicy::{Rollback, Wal};
    for policy in [Wal, Rollback] {
        let mut s = Memory::default();
        let db = Database::new([1; 16]);
        db.initialize_with_policy(&mut s, policy).unwrap();
        db.write_cookie(&mut s, 17, 42).unwrap();
        let before = s.rows.clone();
        let reopened = Database::new([1; 16]);
        assert_eq!(reopened.journal_policy(&mut s).unwrap(), policy);
        reopened.initialize(&mut s).unwrap();
        reopened.initialize_with_policy(&mut s, policy).unwrap();
        assert_eq!(s.rows, before);
        let mut header = db.scope_prefix();
        header.extend([0, 0]);
        assert_eq!(
            s.rows[&header],
            vec![5, u8::from(policy == Wal), 0, 0, 0, 0, 0]
        );
        // Earlier decoders must not open a format whose materialization state
        // they cannot preserve.
        assert!(!matches!(s.rows[&header].as_slice(), [1] | [2, 0 | 1]));
    }
    let mut s = Memory::default();
    let db = Database::new([2; 16]);
    db.initialize(&mut s).unwrap();
    assert_eq!(db.journal_policy(&mut s).unwrap(), Wal);
}

#[test]
fn journal_policy_initialization_cannot_switch_an_existing_database() {
    use mako_sql_storage::JournalPolicy::{Rollback, Wal};
    for (actual, requested) in [(Wal, Rollback), (Rollback, Wal)] {
        let mut s = Memory::default();
        let db = Database::new([1; 16]);
        db.initialize_with_policy(&mut s, actual).unwrap();
        let tree = db.create_tree(&mut s, Kind::Table).unwrap();
        insert(&mut s, tree, 7);
        let outer = s.savepoint().unwrap();
        db.write_cookie(&mut s, 1, 99).unwrap();
        let before = s.rows.clone();
        s.clear_trace();
        assert!(matches!(
            db.initialize_with_policy(&mut s, requested),
            Err(Error::Invalid("database journal policy differs"))
        ));
        assert_eq!(s.rows, before);
        assert!(s.writes.is_empty());
        assert_eq!(db.journal_policy(&mut s).unwrap(), actual);
        s.rollback_to(outer).unwrap();
        s.release(outer).unwrap();
        assert_eq!(db.read_cookie(&mut s, 1).unwrap(), 0);
        assert_eq!(tree.count(&mut s).unwrap(), 1);
    }
}

#[test]
fn journal_policy_creation_rolls_back_each_failed_write_and_can_retry() {
    use mako_sql_storage::JournalPolicy::{Rollback, Wal};
    for policy in [Wal, Rollback] {
        let db = Database::new([1; 16]);
        let mut success = Memory::default();
        db.initialize_with_policy(&mut success, policy).unwrap();
        for nth in 1..=success.writes.len() {
            let mut s = Memory {
                failure: Some(nth),
                ..Memory::default()
            };
            assert!(db.initialize_with_policy(&mut s, policy).is_err());
            assert!(s.rows.is_empty());
            assert!(s.marks.is_empty());
            db.initialize_with_policy(&mut s, policy).unwrap();
            assert_eq!(db.journal_policy(&mut s).unwrap(), policy);
        }
    }
}

#[test]
fn journal_policy_decoder_rejects_unknown_and_malformed_headers_without_effects() {
    use mako_sql_storage::JournalPolicy::{Rollback, Wal};
    let (base, db, _) = setup();
    let mut header = db.scope_prefix();
    header.extend([0, 0]);
    for bytes in [
        vec![],
        vec![0],
        vec![1],
        vec![1, 0],
        vec![2],
        vec![2, 0],
        vec![2, 1],
        vec![2, 2],
        vec![2, 0, 0],
        vec![4, 0],
        vec![5, 2, 0, 0, 0, 0, 0],
        vec![5, 0, 0, 0, 0, 1, 0],
        vec![5, 1, 0, 0, 0, 3, 0],
        vec![5, 1, 0, 0, 2, 0, 0],
        vec![5, 1, 0, 0, 0, 0, 0, 0],
    ] {
        let mut s = base.clone();
        s.rows.insert(header.clone(), bytes);
        let before = s.rows.clone();
        assert!(matches!(db.journal_policy(&mut s), Err(Error::Corrupt(_))));
        assert!(matches!(db.initialize(&mut s), Err(Error::Corrupt(_))));
        for policy in [Wal, Rollback] {
            assert!(matches!(
                db.initialize_with_policy(&mut s, policy),
                Err(Error::Corrupt(_))
            ));
        }
        assert_eq!(s.rows, before);
    }
    let mut s = base;
    s.rows.insert(header, vec![5, 1, 0, 0, 0, 16, 0]);
    assert_eq!(db.journal_policy(&mut s).unwrap(), Wal);
}

#[test]
fn journal_policies_are_independent_between_namespaces() {
    use mako_sql_storage::JournalPolicy::{Rollback, Wal};
    let mut s = Memory::default();
    let wal = Database::new([1; 16]);
    let rollback = Database::new([2; 16]);
    wal.initialize_with_policy(&mut s, Wal).unwrap();
    rollback.initialize_with_policy(&mut s, Rollback).unwrap();
    assert_eq!(wal.journal_policy(&mut s).unwrap(), Wal);
    assert_eq!(rollback.journal_policy(&mut s).unwrap(), Rollback);
    wal.write_cookie(&mut s, 1, 7).unwrap();
    rollback.write_cookie(&mut s, 1, 9).unwrap();
    assert_eq!(wal.read_cookie(&mut s, 1).unwrap(), 7);
    assert_eq!(rollback.read_cookie(&mut s, 1).unwrap(), 9);
}

#[test]
fn identical_records_preserve_read_dependencies_without_staging_mutations() {
    let (mut s, _, tree) = setup();
    for n in 0..300 {
        insert(&mut s, tree, n);
    }
    let before = s.rows.clone();
    let objects = s.object_id;
    s.clear_trace();
    assert!(!tree
        .put(&mut s, &rowid_key(91), &91i64.to_le_bytes(), compare)
        .unwrap());
    assert!(
        s.writes.is_empty(),
        "an unchanged record must not publish a new value"
    );
    assert_eq!(s.rows, before);
    assert_eq!(s.object_id, objects);
    let values = s
        .reads
        .iter()
        .filter(|key| key.len() == 96 && key[63] == 2)
        .collect::<Vec<_>>();
    assert_eq!(values.len(), 1, "keep the original value dependency");
    assert_eq!(s.rows[values[0]], 91i64.to_le_bytes());
}

#[test]
fn journal_policy_transition_shares_outer_undo_with_rows_and_cookies() {
    use mako_sql_storage::JournalPolicy::{Rollback, Wal};
    for (before, after) in [(Wal, Rollback), (Rollback, Wal)] {
        let (mut s, db, tree) = setup();
        if before == Rollback {
            db.set_journal_policy(&mut s, before).unwrap();
        }
        insert(&mut s, tree, 7);
        db.write_cookie(&mut s, 17, 42).unwrap();
        let original = s.rows.clone();
        let mark = s.savepoint().unwrap();
        db.set_journal_policy(&mut s, after).unwrap();
        insert(&mut s, tree, 9);
        db.write_cookie(&mut s, 17, 43).unwrap();
        assert_eq!(db.journal_policy(&mut s).unwrap(), after);
        assert_eq!(tree.count(&mut s).unwrap(), 2);
        assert_eq!(db.read_cookie(&mut s, 17).unwrap(), 43);
        s.rollback_to(mark).unwrap();
        s.release(mark).unwrap();
        assert_eq!(s.rows, original);
        assert_eq!(db.journal_policy(&mut s).unwrap(), before);
        db.set_journal_policy(&mut s, after).unwrap();
        let mut header = db.scope_prefix();
        header.extend([0, 0]);
        assert_eq!(
            s.rows[&header],
            vec![5, u8::from(after == Wal), 0, 0, 0, 0, 0]
        );
        let other = Database::new([9; 16]);
        other.initialize_with_policy(&mut s, before).unwrap();
        assert_eq!(other.journal_policy(&mut s).unwrap(), before);
        assert_eq!(db.journal_policy(&mut s).unwrap(), after);
    }
}

#[test]
fn journal_policy_transition_failure_preserves_header_rows_and_outer_mark() {
    use mako_sql_storage::JournalPolicy::{Rollback, Wal};
    for (before, after) in [(Wal, Rollback), (Rollback, Wal)] {
        let (mut s, db, tree) = setup();
        if before == Rollback {
            db.set_journal_policy(&mut s, before).unwrap();
        }
        insert(&mut s, tree, 7);
        let original = s.rows.clone();
        let mark = s.savepoint().unwrap();
        s.failure = Some(1);
        assert_eq!(
            db.set_journal_policy(&mut s, after),
            Err(Error::Backend("injected write failure"))
        );
        assert_eq!(s.rows, original);
        assert_eq!(s.marks.len(), 1);
        assert_eq!(db.journal_policy(&mut s).unwrap(), before);
        db.set_journal_policy(&mut s, after).unwrap();
        s.rollback_to(mark).unwrap();
        s.release(mark).unwrap();
        assert_eq!(s.rows, original);
    }
}

#[test]
fn journal_policy_transition_rejects_bad_headers_and_preserves_same_policy_encoding() {
    use mako_sql_storage::JournalPolicy::{Rollback, Wal};
    let (base, db, _) = setup();
    let mut header = db.scope_prefix();
    header.extend([0, 0]);
    for value in [
        None,
        Some(vec![]),
        Some(vec![1]),
        Some(vec![2]),
        Some(vec![2, 0]),
        Some(vec![2, 1]),
        Some(vec![2, 2]),
        Some(vec![4, 0]),
        Some(vec![1, 0]),
    ] {
        for target in [Wal, Rollback] {
            let mut s = base.clone();
            if let Some(value) = &value {
                s.rows.insert(header.clone(), value.clone());
            } else {
                s.rows.remove(&header);
            }
            let original = s.rows.clone();
            assert!(matches!(
                db.set_journal_policy(&mut s, target),
                Err(Error::Corrupt(_))
            ));
            assert_eq!(s.rows, original);
            assert!(s.marks.is_empty());
        }
    }
    let mut s = base;
    for (bytes, policy) in [
        (vec![5, 1, 0, 0, 0, 0, 0], Wal),
        (vec![5, 1, 0, 0, 0, 32, 0], Wal),
        (vec![5, 0, 0, 0, 0, 2, 0], Rollback),
    ] {
        s.rows.insert(header.clone(), bytes);
        let original = s.rows.clone();
        s.clear_trace();
        db.set_journal_policy(&mut s, policy).unwrap();
        assert_eq!(s.rows, original);
        assert!(s.writes.is_empty());
    }
}

#[path = "support/capacity.rs"]
mod capacity;
#[path = "support/integrity.rs"]
mod integrity;
#[path = "support/record_chunks.rs"]
mod record_chunks;

#[path = "support/rebuild.rs"]
mod rebuild;

#[path = "support/import.rs"]
mod import;

#[path = "support/record_writer.rs"]
mod record_writer;

#[test]
fn sqlite_format_v5_reads_page_metadata_without_changing_catalog() {
    let (mut s, db, tree) = setup();
    insert(&mut s, tree, 7);
    db.write_cookie(&mut s, 1, 42).unwrap();
    let mut header = db.scope_prefix();
    header.extend([0, 0]);
    s.rows.insert(header, vec![5, 0, 0, 0, 0, 32, 0]);
    let before = s.rows.clone();
    assert_eq!(
        db.journal_policy(&mut s).unwrap(),
        mako_sql_storage::JournalPolicy::Rollback
    );
    assert_eq!(db.read_cookie(&mut s, 1).unwrap(), 42);
    assert_eq!(tree.count(&mut s).unwrap(), 1);
    db.initialize(&mut s).unwrap();
    assert_eq!(s.rows, before);
}

#[test]
fn sqlite_format_v5_rejects_ambiguous_legacy_headers_without_recreating_rows() {
    let (base, db, _) = setup();
    let mut header = db.scope_prefix();
    header.extend([0, 0]);
    for bytes in [
        vec![4, 0, 0, 0, 0, 0],
        vec![4, 1, 0, 0, 16, 0],
        vec![1],
        vec![2, 0],
        vec![2, 1],
        vec![3, 0, 0, 0, 0, 0],
        vec![3, 1, 0, 0, 16, 0],
    ] {
        let mut s = base.clone();
        s.rows.insert(header.clone(), bytes);
        let before = s.rows.clone();
        assert!(matches!(db.journal_policy(&mut s), Err(Error::Corrupt(_))));
        assert!(matches!(db.initialize(&mut s), Err(Error::Corrupt(_))));
        assert_eq!(s.rows, before);
    }
}

#[test]
fn page_size_materialization_preserves_policy_namespace_and_outer_undo() {
    use mako_sql_storage::JournalPolicy::{Rollback, Wal};
    for size in [512, 1024, 2048, 4096, 8192, 16384, 32768, 65536] {
        for policy in [Wal, Rollback] {
            let (mut s, db, tree) = setup();
            db.set_journal_policy(&mut s, policy).unwrap();
            let other = Database::new([3; 16]);
            other.initialize(&mut s).unwrap();
            assert_eq!(db.page_size(&mut s).unwrap(), None);
            let before = s.rows.clone();
            let outer = s.savepoint().unwrap();
            assert_eq!(db.materialize_page_size(&mut s, size).unwrap(), size);
            insert(&mut s, tree, 7);
            db.write_cookie(&mut s, 1, 42).unwrap();
            assert_eq!(db.page_size(&mut s).unwrap(), Some(size));
            assert_eq!(other.page_size(&mut s).unwrap(), None);
            let changed_policy = if policy == Wal { Rollback } else { Wal };
            db.set_journal_policy(&mut s, changed_policy).unwrap();
            assert_eq!(db.page_size(&mut s).unwrap(), Some(size));
            let changed = s.rows.clone();
            s.clear_trace();
            assert_eq!(db.materialize_page_size(&mut s, 4096).unwrap(), size);
            assert_eq!(s.rows, changed);
            assert!(s.writes.is_empty());
            // The storage contract shares the caller's ordinary undo. The
            // SQL adapter restages materialization on SQL ROLLBACK TO only.
            s.rollback_to(outer).unwrap();
            s.release(outer).unwrap();
            assert_eq!(s.rows, before);
            assert_eq!(db.page_size(&mut s).unwrap(), None);
            assert_eq!(db.journal_policy(&mut s).unwrap(), policy);
        }
    }
}

#[test]
fn page_size_materialization_failure_preserves_rows_and_existing_savepoint() {
    let (mut s, db, tree) = setup();
    insert(&mut s, tree, 7);
    let outer = s.savepoint().unwrap();
    let before = s.rows.clone();
    s.failure = Some(1);
    assert_eq!(
        db.materialize_page_size(&mut s, 8192),
        Err(Error::Backend("injected write failure"))
    );
    assert_eq!(s.rows, before);
    assert_eq!(s.marks.len(), 1);
    assert_eq!(db.page_size(&mut s).unwrap(), None);
    assert_eq!(db.materialize_page_size(&mut s, 8192).unwrap(), 8192);
    s.rollback_to(outer).unwrap();
    s.release(outer).unwrap();
    assert_eq!(s.rows, before);
}

#[test]
fn page_size_invalid_requests_and_damaged_formats_do_not_change_rows() {
    let (base, db, _) = setup();
    for persisted in [false, true] {
        let mut s = base.clone();
        if persisted {
            db.materialize_page_size(&mut s, 8192).unwrap();
        }
        let before = s.rows.clone();
        for requested in [0, 1, 256, 1000, 65537, 131072, u32::MAX] {
            assert!(matches!(
                db.materialize_page_size(&mut s, requested),
                Err(Error::Invalid(_))
            ));
            assert_eq!(s.rows, before);
            assert!(s.marks.is_empty());
        }
    }
    let mut header = db.scope_prefix();
    header.extend([0, 0]);
    for bytes in [
        vec![1],
        vec![2, 1],
        vec![5, 1, 0, 0, 0, 3, 0],
        vec![5, 1, 0, 0, 2, 0, 0],
    ] {
        let mut s = base.clone();
        s.rows.insert(header.clone(), bytes);
        let before = s.rows.clone();
        assert!(matches!(db.page_size(&mut s), Err(Error::Corrupt(_))));
        assert!(matches!(
            db.materialize_page_size(&mut s, 8192),
            Err(Error::Corrupt(_))
        ));
        assert_eq!(s.rows, before);
        assert!(s.marks.is_empty());
    }
}

#[test]
fn seek_path_matches_fresh_searches_across_levels_and_directions() {
    let (mut s, _, tree) = setup();
    for n in 0..300 {
        insert(&mut s, tree, n * 2);
    }
    let mut path = tree.seek_path(&mut s).unwrap();
    let mut seed = 129;
    for n in (-2..603).chain((0..300).map(|_| (random(&mut seed) % 600) as i64)) {
        for op in [Seek::Ge, Seek::Gt, Seek::Le, Seek::Lt] {
            let key = rowid_key(n);
            let expected = tree.seek(&mut s, &key, op, compare).unwrap();
            assert_eq!(path.seek(&mut s, &key, op, compare).unwrap(), expected);
        }
    }
    let key = rowid_key(296);
    let expected = path.seek(&mut s, &key, Seek::Ge, compare).unwrap();
    s.clear_trace();
    assert_eq!(
        path.seek(&mut s, &key, Seek::Ge, compare).unwrap(),
        expected
    );
    assert_eq!(s.reads.len(), 1, "only the payload requires another read");
}
