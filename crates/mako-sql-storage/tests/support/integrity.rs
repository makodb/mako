use super::*;

fn check(s: &mut Memory, db: Database, tree: Tree) -> Result<(), &'static str> {
    db.integrity_check(
        s,
        &[(1, Kind::Table), (tree.id(), Kind::Index)],
        |_, a, b| compare(a, b),
        |_, _| Ok(()),
    )
}

fn check_selected(s: &mut Memory, db: Database, tree: Tree) -> Result<(), &'static str> {
    db.integrity_check_selected(
        s,
        &[(tree.id(), Kind::Index)],
        |id, a, b| {
            assert_eq!(id, tree.id());
            compare(a, b)
        },
        |id, _| {
            assert_eq!(id, tree.id());
            Ok(())
        },
    )
}

#[test]
fn selected_integrity_accepts_private_rows_and_ignores_retired_generations() {
    let (mut s, db, tree) = setup();
    check_selected(&mut s, db, tree).unwrap();
    for n in 0..80 {
        insert(&mut s, tree, n);
    }
    tree.clear(&mut s).unwrap();
    for n in 80..160 {
        insert(&mut s, tree, n);
    }
    let unrelated = db.create_tree(&mut s, Kind::Index).unwrap();
    insert(&mut s, unrelated, 999);
    let before = s.rows.clone();
    s.clear_trace();
    check_selected(&mut s, db, tree).unwrap();
    assert_eq!(s.rows, before);
    assert!(s.writes.is_empty());
    assert!(s.reads.iter().all(|key| {
        !(key[22] == 1 || key[22] == 2) || key[23..31] != unrelated.id().to_be_bytes()
    }));
    // The complete operation still rejects an incomplete root description.
    assert!(matches!(check(&mut s, db, tree), Err(Error::Corrupt(_))));
    db.integrity_check(
        &mut s,
        &[
            (1, Kind::Table),
            (tree.id(), Kind::Index),
            (unrelated.id(), Kind::Index),
        ],
        |_, a, b| compare(a, b),
        |_, _| Ok(()),
    )
    .unwrap();
}

#[test]
fn selected_integrity_ignores_an_unselected_corrupt_tree() {
    let (mut s, db, tree) = setup();
    insert(&mut s, tree, 1);
    let unrelated = db.create_tree(&mut s, Kind::Index).unwrap();
    insert(&mut s, unrelated, 2);
    let missing = s
        .rows
        .keys()
        .find(|key| key[22] == 2 && key[23..31] == unrelated.id().to_be_bytes() && key[63] == 0)
        .unwrap()
        .clone();
    s.rows.remove(&missing);
    check_selected(&mut s, db, tree).unwrap();
    assert!(matches!(
        db.integrity_check(
            &mut s,
            &[
                (1, Kind::Table),
                (tree.id(), Kind::Index),
                (unrelated.id(), Kind::Index)
            ],
            |_, a, b| compare(a, b),
            |_, _| Ok(()),
        ),
        Err(Error::Corrupt("missing node"))
    ));
    assert!(matches!(
        check_selected(&mut s, db, unrelated),
        Err(Error::Corrupt("missing node"))
    ));
}

#[test]
fn selected_integrity_rejects_missing_objects_orphans_and_wrong_byte_counts() {
    let (mut s, db, tree) = setup();
    for n in 0..40 {
        insert(&mut s, tree, n);
    }
    let keys: Vec<_> = s
        .rows
        .keys()
        .filter(|key| key[22] == 2 && key[23..31] == tree.id().to_be_bytes())
        .cloned()
        .collect();
    for key in &keys {
        let mut damaged = s.clone();
        damaged.rows.remove(key);
        assert!(
            matches!(
                check_selected(&mut damaged, db, tree),
                Err(Error::Corrupt(_))
            ),
            "missing {key:?}"
        );
    }
    for kind in 0..=3 {
        let mut damaged = s.clone();
        let mut key = keys[0].clone();
        key[63] = kind;
        key[64..].fill(255);
        damaged.rows.insert(key, vec![1]);
        assert!(
            matches!(
                check_selected(&mut damaged, db, tree),
                Err(Error::Corrupt(_))
            ),
            "orphan {kind}"
        );
    }
    let metadata = s
        .rows
        .iter_mut()
        .find(|(key, _)| key[22] == 1 && key[23..31] == tree.id().to_be_bytes())
        .unwrap()
        .1;
    assert_eq!(metadata.len(), 42);
    metadata[41] ^= 1;
    assert_eq!(
        check_selected(&mut s, db, tree),
        Err(Error::Corrupt("live tree byte count mismatch"))
    );
}

#[test]
fn selected_integrity_rejects_invalid_roots_and_retired_live_generation() {
    let (mut s, db, tree) = setup();
    for roots in [
        vec![(0, Kind::Table)],
        vec![(99, Kind::Index)],
        vec![(tree.id(), Kind::Table)],
        vec![(tree.id(), Kind::Index), (tree.id(), Kind::Index)],
    ] {
        assert!(matches!(
            db.integrity_check_selected(&mut s, &roots, |_, a, b| compare(a, b), |_, _| Ok(())),
            Err(Error::Corrupt(_))
        ));
    }
    let metadata = s
        .rows
        .iter()
        .find(|(key, _)| key[22] == 1 && key[23..31] == tree.id().to_be_bytes())
        .unwrap()
        .1;
    let mut gc = db.scope_prefix();
    gc.push(3);
    gc.extend(tree.id().to_be_bytes());
    gc.extend(&metadata[2..34]);
    s.rows.insert(gc, vec![]);
    assert_eq!(
        check_selected(&mut s, db, tree),
        Err(Error::Corrupt("GC generation ownership"))
    );
}

#[test]
fn selected_integrity_propagates_record_and_comparison_errors() {
    let (mut s, db, tree) = setup();
    insert(&mut s, tree, 1);
    insert(&mut s, tree, 2);
    let roots = [(tree.id(), Kind::Index)];
    assert_eq!(
        db.integrity_check_selected(
            &mut s,
            &roots,
            |_, a, b| compare(a, b),
            |_, _| Err(Error::Backend("record unavailable"))
        ),
        Err(Error::Backend("record unavailable"))
    );
    assert_eq!(
        db.integrity_check_selected(
            &mut s,
            &roots,
            |_, _, _| Err(Error::Backend("comparison unavailable")),
            |_, _| Ok(())
        ),
        Err(Error::Backend("comparison unavailable"))
    );
    assert_eq!(
        db.integrity_check_selected(&mut s, &roots, |_, a, b| Ok(b.cmp(a)), |_, _| Ok(())),
        Err(Error::Corrupt("tree key order"))
    );
}

#[test]
fn integrity_accepts_empty_populated_and_retired_generations_without_writes() {
    let (mut s, db, tree) = setup();
    check(&mut s, db, tree).unwrap();
    for n in 0..300 {
        insert(&mut s, tree, n);
    }
    for n in (0..300).step_by(3) {
        tree.delete(&mut s, &rowid_key(n), compare).unwrap();
    }
    let before = s.rows.clone();
    s.clear_trace();
    check(&mut s, db, tree).unwrap();
    assert_eq!(s.rows, before);
    assert!(s.writes.is_empty());
    tree.clear(&mut s).unwrap();
    insert(&mut s, tree, 1000);
    let dropped = db.create_tree(&mut s, Kind::Table).unwrap();
    insert(&mut s, dropped, 9);
    dropped.destroy(&mut s).unwrap();
    check(&mut s, db, tree).unwrap();
    while !db.collect(&mut s, 3).unwrap() {
        check(&mut s, db, tree).unwrap();
    }
    check(&mut s, db, tree).unwrap();
}

#[test]
fn integrity_checks_external_keys_and_frontend_comparator() {
    let (mut s, db, tree) = setup();
    for n in 0u16..90 {
        let mut key = n.to_be_bytes().to_vec();
        key.resize(90, 42);
        tree.put(&mut s, &key, &[8; 80], |a, b| Ok(b.cmp(a)))
            .unwrap();
    }
    db.integrity_check(
        &mut s,
        &[(1, Kind::Table), (tree.id(), Kind::Index)],
        |_, a, b| Ok(b.cmp(a)),
        |_, _| Ok(()),
    )
    .unwrap();
    assert!(matches!(check(&mut s, db, tree), Err(Error::Corrupt(_))));
}

#[test]
fn integrity_rejects_missing_or_extra_schema_roots_and_kind_mismatch() {
    let (mut s, db, tree) = setup();
    for roots in [
        vec![(1, Kind::Table)],
        vec![(1, Kind::Table), (tree.id(), Kind::Table)],
        vec![
            (1, Kind::Table),
            (tree.id(), Kind::Index),
            (99, Kind::Table),
        ],
        vec![
            (1, Kind::Table),
            (tree.id(), Kind::Index),
            (tree.id(), Kind::Index),
        ],
    ] {
        assert!(matches!(
            db.integrity_check(&mut s, &roots, |_, a, b| compare(a, b), |_, _| Ok(())),
            Err(Error::Corrupt(_))
        ));
    }
}

#[test]
fn integrity_rejects_missing_and_unreachable_objects() {
    let (mut s, db, tree) = setup();
    for n in 0..40 {
        insert(&mut s, tree, n);
    }
    let object_keys: Vec<_> = s.rows.keys().filter(|k| k[22] == 2).cloned().collect();
    for key in &object_keys {
        let mut damaged = s.clone();
        damaged.rows.remove(key);
        assert!(
            matches!(check(&mut damaged, db, tree), Err(Error::Corrupt(_))),
            "missing {key:?}"
        );
    }
    for kind in 0..3 {
        let mut damaged = s.clone();
        let mut key = object_keys[0].clone();
        key[63] = kind;
        key[64..].fill(255);
        damaged.rows.insert(key, vec![1, 1, 0]);
        assert!(
            matches!(check(&mut damaged, db, tree), Err(Error::Corrupt(_))),
            "orphan kind {kind}"
        );
    }
}

#[test]
fn integrity_rejects_bad_header_allocator_cookie_and_unknown_namespace_keys() {
    let (s, db, tree) = setup();
    for (suffix, value) in [
        (vec![0, 0], vec![99]),
        (vec![0, 1], 2i64.to_be_bytes().to_vec()),
        (vec![0, 2, 0, 0, 0, 1], vec![0]),
        (vec![0, 9], vec![]),
        (vec![4], vec![]),
        (vec![], vec![]),
    ] {
        let mut damaged = s.clone();
        let mut key = db.scope_prefix();
        key.extend(suffix);
        damaged.rows.insert(key, value);
        assert!(matches!(
            check(&mut damaged, db, tree),
            Err(Error::Corrupt(_))
        ));
    }
}

#[test]
fn integrity_rejects_gc_of_live_generation_and_missing_gc_job() {
    let (mut s, db, tree) = setup();
    insert(&mut s, tree, 1);
    tree.clear(&mut s).unwrap();
    check(&mut s, db, tree).unwrap();
    let gc = s.rows.keys().find(|k| k[22] == 3).unwrap().clone();
    let mut damaged = s.clone();
    damaged.rows.remove(&gc);
    assert!(matches!(
        check(&mut damaged, db, tree),
        Err(Error::Corrupt(_))
    ));
    let metadata = s
        .rows
        .iter()
        .find(|(k, _)| k[22] == 1 && k[30] == tree.id() as u8)
        .unwrap()
        .1;
    let mut bad_job = gc;
    bad_job[31..].copy_from_slice(&metadata[2..34]);
    s.rows.insert(bad_job, vec![]);
    assert!(matches!(check(&mut s, db, tree), Err(Error::Corrupt(_))));
}

#[test]
fn integrity_propagates_frontend_record_errors() {
    let (mut s, db, tree) = setup();
    insert(&mut s, tree, 1);
    assert_eq!(
        db.integrity_check(
            &mut s,
            &[(1, Kind::Table), (tree.id(), Kind::Index)],
            |_, a, b| compare(a, b),
            |_, _| Err(Error::Backend("record error"))
        ),
        Err(Error::Backend("record error"))
    );
}

#[test]
fn integrity_rejects_duplicate_records_shared_children_and_invalid_separator_order() {
    let (mut s, db, tree) = setup();
    for n in 0..80 {
        insert(&mut s, tree, n);
    }
    let root_key = s
        .rows
        .keys()
        .find(|key| {
            key[22] == 2 && key[30] == tree.id() as u8 && key[63] == 0 && key[64..] == [0; 32]
        })
        .unwrap()
        .clone();
    let root = s.rows[&root_key].clone();
    assert_eq!(root[1], 0);
    let entries = usize::from(root[2]);
    let children_at = 3 + entries * 41;
    // Point the last child to the first child, crossing disjoint key ranges.
    let mut damaged = s.clone();
    damaged.rows.get_mut(&root_key).unwrap()
        [children_at + entries * 32..children_at + (entries + 1) * 32]
        .copy_from_slice(&root[children_at..children_at + 32]);
    assert!(matches!(
        check(&mut damaged, db, tree),
        Err(Error::Corrupt(_))
    ));
    // A separator with a valid rowid encoding outside its child's range.
    let mut damaged = s.clone();
    damaged.rows.get_mut(&root_key).unwrap()[36..44].copy_from_slice(&rowid_key(-999));
    assert!(matches!(
        check(&mut damaged, db, tree),
        Err(Error::Corrupt("tree key order"))
    ));
    // Record IDs may not alias across distinct nodes even with different keys.
    let leaves: Vec<_> = s
        .rows
        .iter()
        .filter(|(k, v)| k[22] == 2 && k[30] == tree.id() as u8 && k[63] == 0 && v[1] == 1)
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let mut damaged = s.clone();
    damaged.rows.get_mut(&leaves[1].0).unwrap()[3..35].copy_from_slice(&leaves[0].1[3..35]);
    assert!(matches!(
        check(&mut damaged, db, tree),
        Err(Error::Corrupt("duplicate object identity"))
    ));
}

#[test]
fn integrity_scans_are_paged_and_reject_bad_provider_results() {
    struct ScanStore {
        memory: Memory,
        fault: u8,
        calls: usize,
    }
    impl Read for ScanStore {
        type Error = &'static str;
        fn get(&mut self, key: &[u8]) -> std::result::Result<Option<Vec<u8>>, Self::Error> {
            self.memory.get(key)
        }
        fn scan_prefix_batch(
            &mut self,
            prefix: &[u8],
            after: Option<&[u8]>,
            through: Option<&[u8]>,
        ) -> std::result::Result<Rows, Self::Error> {
            let mut rows = self.scan_prefix_after(prefix, after, 3)?;
            if let Some(end) = through {
                rows.retain(|(k, _)| k.as_slice() <= end);
            }
            if self.fault == 5 && !rows.is_empty() {
                rows.resize(65, rows[0].clone());
            }
            Ok(rows)
        }
        fn scan_prefix_after(
            &mut self,
            prefix: &[u8],
            after: Option<&[u8]>,
            limit: usize,
        ) -> std::result::Result<Rows, Self::Error> {
            assert!(limit <= 16);
            self.calls += 1;
            if self.fault == 4 {
                return Err("scan unavailable");
            }
            let mut rows = self.memory.scan_prefix_after(prefix, after, limit)?;
            if !rows.is_empty() {
                match self.fault {
                    1 => rows[0].0 = b"outside".to_vec(),
                    2 => rows.push(rows[0].clone()),
                    3 if after.is_some() => rows[0].0 = after.unwrap().to_vec(),
                    _ => (),
                }
            }
            Ok(rows)
        }
    }
    let (mut memory, db, tree) = setup();
    for n in 0..40 {
        insert(&mut memory, tree, n);
    }
    for fault in 0..=5 {
        let mut s = ScanStore {
            memory: memory.clone(),
            fault,
            calls: 0,
        };
        let result = db.integrity_check(
            &mut s,
            &[(1, Kind::Table), (tree.id(), Kind::Index)],
            |_, a, b| compare(a, b),
            |_, _| Ok(()),
        );
        match fault {
            0 => {
                result.unwrap();
                assert!(s.calls > 3);
            }
            4 => assert_eq!(result, Err(Error::Backend("scan unavailable"))),
            5 => assert_eq!(result, Err(Error::Corrupt("oversized prefix scan"))),
            _ => assert!(matches!(result, Err(Error::Corrupt(_)))),
        }
    }
}

#[test]
fn integrity_rejects_unequal_leaf_depth_and_ignores_other_namespaces() {
    let (mut s, db, tree) = setup();
    for n in 0..300 {
        insert(&mut s, tree, n);
    }
    let other = Database::new([2; 16]);
    other.initialize(&mut s).unwrap();
    other.catalog().put(&mut s, &[255], &[0], compare).unwrap();
    check(&mut s, db, tree).unwrap();
    let key = s
        .rows
        .iter()
        .find(|(k, v)| {
            k[22] == 2
                && k[30] == tree.id() as u8
                && k[6..22] == [1; 16]
                && k[63] == 0
                && k[64..] != [0; 32]
                && v[1] == 0
        })
        .unwrap()
        .0
        .clone();
    let node = s.rows.get_mut(&key).unwrap();
    node[1] = 1;
    node.truncate(3 + usize::from(node[2]) * 41);
    assert!(matches!(
        check(&mut s, db, tree),
        Err(Error::Corrupt("unequal leaf depth"))
    ));
}

#[test]
fn integrity_bounds_remaining_range_and_checks_the_tail() {
    struct Bounded {
        memory: Memory,
        bounded: usize,
    }
    impl Read for Bounded {
        type Error = &'static str;
        fn get(&mut self, key: &[u8]) -> std::result::Result<Option<Vec<u8>>, Self::Error> {
            self.memory.get(key)
        }
        fn scan_prefix_after(
            &mut self,
            prefix: &[u8],
            after: Option<&[u8]>,
            limit: usize,
        ) -> std::result::Result<Rows, Self::Error> {
            self.memory.scan_prefix_after(prefix, after, limit)
        }
        fn scan_prefix_batch(
            &mut self,
            prefix: &[u8],
            after: Option<&[u8]>,
            through: Option<&[u8]>,
        ) -> std::result::Result<Rows, Self::Error> {
            let mut rows = self.scan_prefix_after(prefix, after, usize::MAX)?;
            if let Some(end) = through {
                self.bounded += 1;
                assert!(end.starts_with(prefix));
                rows.retain(|(key, _)| key.as_slice() <= end);
            }
            // Include extra control records before the first expected key.
            assert!(
                rows.len() <= 72,
                "requested {} remaining objects",
                rows.len()
            );
            rows.truncate(31);
            Ok(rows)
        }
    }
    let (mut memory, db, tree) = setup();
    for n in 0..256 {
        insert(&mut memory, tree, n);
    }
    let mut store = Bounded { memory, bounded: 0 };
    let validate = |s: &mut Bounded| {
        db.integrity_check(
            s,
            &[(1, Kind::Table), (tree.id(), Kind::Index)],
            |_, a, b| compare(a, b),
            |_, _| Ok(()),
        )
    };
    validate(&mut store).unwrap();
    assert!(store.bounded >= 4);
    for pos in [63, store.memory.rows.len() - 1] {
        let mut key = store.memory.rows.keys().nth(pos).unwrap().clone();
        key.push(0);
        assert!(store.memory.rows.insert(key.clone(), vec![]).is_none());
        assert!(matches!(validate(&mut store), Err(Error::Corrupt(_))));
        store.memory.rows.remove(&key);
    }
}
