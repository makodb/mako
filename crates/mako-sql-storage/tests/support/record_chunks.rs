use super::*;

fn check(s: &mut Memory, db: Database, tree: Tree) {
    db.integrity_check(
        s,
        &[(1, Kind::Table), (tree.id(), Kind::Index)],
        |_, a, b| compare(a, b),
        |_, _| Ok(()),
    )
    .unwrap();
    db.integrity_check_selected(
        s,
        &[(tree.id(), Kind::Index)],
        |_, a, b| compare(a, b),
        |_, _| Ok(()),
    )
    .unwrap();
}

#[test]
fn large_keys_and_values_survive_replace_savepoint_and_delete() {
    let (mut s, db, tree) = setup();
    let key = vec![7; 1_720_000];
    let value = vec![8; 2_000_000];
    tree.put(&mut s, &key, &value, compare).unwrap();
    assert_eq!(
        tree.first(&mut s).unwrap(),
        Some(Record {
            key: key.clone(),
            value: value.clone()
        })
    );
    check(&mut s, db, tree);
    let before = s.rows.clone();
    s.clear_trace();
    assert!(!tree.put(&mut s, &key, &value, compare).unwrap());
    assert!(s.writes.is_empty());
    let mark = s.savepoint().unwrap();
    tree.put(&mut s, &key, b"small", compare).unwrap();
    check(&mut s, db, tree);
    s.rollback_to(mark).unwrap();
    s.release(mark).unwrap();
    assert_eq!(s.rows, before);
    assert!(tree.delete(&mut s, &key, compare).unwrap());
    assert!(tree.first(&mut s).unwrap().is_none());
    check(&mut s, db, tree);
}

#[test]
fn chunk_boundaries_and_representation_changes_match_an_independent_decoder() {
    let (mut s, db, tree) = setup();
    let mut expected = Image::new();
    for (index, length) in [0, 64, 65, 65535, 65536, 65537, 131072, 131073, 1_720_000]
        .into_iter()
        .enumerate()
    {
        let mut key = vec![index as u8; length];
        // Include empty keys and embedded zero bytes, independently of rowids.
        let value = vec![255 - index as u8; length];
        tree.put(&mut s, &key, &value, compare).unwrap();
        expected.insert(key.clone(), value);
        validate(&s, tree, &expected);
        check(&mut s, db, tree);
        assert!(s.rows.values().all(|value| value.len() <= 65536));
        assert!(s.rows.keys().all(|key| key.len() <= 100));
        for value_length in [length + 65537, 3, 131073, 0] {
            let value = vec![42; value_length];
            tree.put(&mut s, &key, &value, compare).unwrap();
            expected.insert(key.clone(), value);
            validate(&s, tree, &expected);
        }
        tree.delete(&mut s, &key, compare).unwrap();
        expected.remove(&key);
        key.clear();
        validate(&s, tree, &expected);
        check(&mut s, db, tree);
    }
}

#[test]
fn every_chunk_write_failure_restores_records_format_allocation_and_outer_mark() {
    for (old_length, new_length) in [(20, 131073), (131073, 20), (65537, 196609), (196609, 65537)] {
        let (mut original, db, tree) = setup();
        let old_key = vec![7; old_length];
        let new_key = vec![7; new_length];
        let by_first = |a: &[u8], b: &[u8]| Ok(a[0].cmp(&b[0]));
        tree.put(&mut original, &old_key, &old_key, by_first)
            .unwrap();
        let outer = original.savepoint().unwrap();
        let mut success = original.clone();
        success.clear_trace();
        tree.put(&mut success, &new_key, &new_key, by_first)
            .unwrap();
        let writes = success.writes.len();
        assert!(writes > 3);
        for fail in 1..=writes {
            let mut s = original.clone();
            s.failure = Some(fail);
            assert_eq!(
                tree.put(&mut s, &new_key, &new_key, by_first),
                Err(Error::Backend("injected write failure")),
                "write {fail}/{writes}"
            );
            assert_eq!(s.rows, original.rows);
            assert_eq!(s.marks.len(), original.marks.len());
            s.rollback_to(outer).unwrap();
            s.release(outer).unwrap();
            check(&mut s, db, tree);
        }
        let mut success = original.clone();
        success.clear_trace();
        tree.delete(&mut success, &old_key, by_first).unwrap();
        for fail in 1..=success.writes.len() {
            let mut s = original.clone();
            s.failure = Some(fail);
            assert_eq!(
                tree.delete(&mut s, &old_key, by_first),
                Err(Error::Backend("injected write failure"))
            );
            assert_eq!(s.rows, original.rows);
            check(&mut s, db, tree);
        }
    }
}

#[test]
fn chunk_allocation_limits_and_retired_generation_collection_preserve_ownership() {
    let (mut s, db, tree) = setup();
    let before = s.rows.clone();
    s.maximum_pages = Some(db.page_usage(&mut s).unwrap().allocated);
    assert_eq!(
        tree.put(&mut s, b"key", &vec![2; 1_720_000], compare),
        Err(Error::Full)
    );
    assert_eq!(s.rows, before);
    s.maximum_pages = None;
    tree.put(&mut s, b"key", &vec![2; 1_720_000], compare)
        .unwrap();
    assert_eq!(tree.clear(&mut s).unwrap(), 1);
    check(&mut s, db, tree);
    let mut batches = 0;
    while !db.collect(&mut s, 2).unwrap() {
        check(&mut s, db, tree);
        batches += 1;
        assert!(batches < 100);
    }
    assert!(batches > 1);
    check(&mut s, db, tree);
    validate(&s, tree, &Image::new());
}

#[test]
fn malformed_descriptors_and_missing_or_short_chunks_fail_reads_and_integrity() {
    let (mut original, db, tree) = setup();
    tree.put(&mut original, b"key", &vec![9; 131073], compare)
        .unwrap();
    let descriptor = original
        .rows
        .keys()
        .find(|k| k.len() == 96 && k[63] == 4)
        .unwrap()
        .clone();
    let first = original
        .rows
        .keys()
        .find(|k| k.len() == 100 && k[63] == 4)
        .unwrap()
        .clone();
    for damage in 0..8 {
        let mut s = original.clone();
        match damage {
            0 => {
                s.rows.remove(&descriptor);
            }
            1 => {
                s.rows.get_mut(&descriptor).unwrap()[0] = 2;
            }
            2 => {
                s.rows.get_mut(&descriptor).unwrap().pop();
            }
            3 | 4 => {
                let length = if damage == 3 {
                    65536u64
                } else {
                    1_000_000_001u64
                };
                s.rows.get_mut(&descriptor).unwrap()[1..].copy_from_slice(&length.to_be_bytes());
            }
            5 => {
                s.rows.remove(&first);
            }
            6 => {
                s.rows.get_mut(&first).unwrap().pop();
            }
            7 => {
                let metadata = s
                    .rows
                    .keys()
                    .find(|k| k[22] == 1 && k[23..31] == tree.id().to_be_bytes())
                    .unwrap()
                    .clone();
                s.rows.get_mut(&metadata).unwrap()[0] = 2;
            }
            _ => unreachable!(),
        }
        let before = s.rows.clone();
        assert!(
            matches!(tree.first(&mut s), Err(Error::Corrupt(_))),
            "damage {damage}"
        );
        assert!(matches!(
            db.integrity_check_selected(
                &mut s,
                &[(tree.id(), Kind::Index)],
                |_, a, b| compare(a, b),
                |_, _| Ok(())
            ),
            Err(Error::Corrupt(_))
        ));
        assert_eq!(s.rows, before);
    }
}

#[test]
fn extra_chunks_and_duplicate_raw_payloads_are_not_reachable_objects() {
    let (mut original, db, tree) = setup();
    tree.put(&mut original, b"key", &vec![9; 131073], compare)
        .unwrap();
    let descriptor = original
        .rows
        .keys()
        .find(|k| k.len() == 96 && k[63] == 4)
        .unwrap()
        .clone();
    for extra in 0..4 {
        let mut s = original.clone();
        let mut key = descriptor.clone();
        match extra {
            0 => key.extend(3u32.to_be_bytes()),
            1 => key.extend(u32::MAX.to_be_bytes()),
            2 => key[63] = 2,
            3 => key.push(0),
            _ => unreachable!(),
        }
        s.rows.insert(key, vec![1]);
        assert!(matches!(
            db.integrity_check_selected(
                &mut s,
                &[(tree.id(), Kind::Index)],
                |_, a, b| compare(a, b),
                |_, _| Ok(())
            ),
            Err(Error::Corrupt(_))
        ));
        assert!(matches!(
            db.integrity_check(
                &mut s,
                &[(1, Kind::Table), (tree.id(), Kind::Index)],
                |_, a, b| compare(a, b),
                |_, _| Ok(())
            ),
            Err(Error::Corrupt(_))
        ));
    }
}

#[test]
fn legacy_raw_records_remain_readable_across_transactional_tree_promotion() {
    let (mut s, db, tree) = setup();
    tree.put(&mut s, b"key", b"small", compare).unwrap();
    // Construct a valid format-2 image independently of the new payload writer.
    let raw = s
        .rows
        .keys()
        .find(|k| k.len() == 96 && k[63] == 2)
        .unwrap()
        .clone();
    let value = vec![5; 1_000_000];
    s.rows.insert(raw, value.clone());
    let roots: Vec<_> = s.rows.keys().filter(|k| k[22] == 1).cloned().collect();
    let mut used = 0u32;
    for metadata in roots {
        let mut prefix = metadata.clone();
        prefix[22] = 2;
        prefix.extend(&s.rows[&metadata][2..34]);
        let bytes: u64 = s
            .rows
            .iter()
            .filter(|(k, _)| k.starts_with(&prefix))
            .map(|(_, v)| v.len() as u64)
            .sum();
        s.rows.get_mut(&metadata).unwrap()[34..].copy_from_slice(&bytes.to_be_bytes());
        used += bytes.div_ceil(4096).max(1) as u32;
    }
    let ledger = s
        .rows
        .keys()
        .find(|k| k[22] == 0 && k[23] == 3)
        .unwrap()
        .clone();
    let mut charge = used.to_be_bytes().to_vec();
    charge.extend(used.to_be_bytes());
    s.rows.insert(ledger, charge);
    let mut expected = Image::from([(b"key".to_vec(), value)]);
    validate(&s, tree, &expected);
    check(&mut s, db, tree);
    let metadata = s
        .rows
        .keys()
        .find(|k| k[22] == 1 && k[23..31] == tree.id().to_be_bytes())
        .unwrap()
        .clone();
    assert_eq!(s.rows[&metadata][0], 2);
    let before = s.rows.clone();
    let outer = s.savepoint().unwrap();
    tree.put(&mut s, b"other", &vec![7; 2_000_000], compare)
        .unwrap();
    assert_eq!(s.rows[&metadata][0], 3);
    expected.insert(b"other".to_vec(), vec![7; 2_000_000]);
    validate(&s, tree, &expected);
    check(&mut s, db, tree);
    s.rollback_to(outer).unwrap();
    s.release(outer).unwrap();
    assert_eq!(s.rows, before);
    assert_eq!(s.rows[&metadata][0], 2);
    check(&mut s, db, tree);
}
