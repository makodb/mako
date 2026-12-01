use super::*;

fn lost_completion(commit: bool) {
    lost_completion_with_exclusion(commit, false);
}
fn lost_completion_with_exclusion(commit: bool, exclude: bool) {
    lost_completion_with_domains(commit, exclude, false);
}
fn lost_completion_with_domains(commit: bool, exclude: bool, connections: bool) {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let unavailable = Arc::new(AtomicBool::new(!commit));
    let blocked = unavailable.clone();
    let once = Arc::new(AtomicBool::new(true));
    let inject = once.clone();
    let service = nodes[1].service.clone();
    let mut proxy = RpcServer::start(&nodes[1].network, "127.0.0.1:0", move |message, respond| {
        if matches!(&message, Message::Transaction(r) if matches!(r.action, TransactionAction::Decide { outcome: Outcome::Abort, .. })) && blocked.load(Ordering::Acquire) {
            respond(Reply::Error(Error::new(ErrorCode::Transport, "alias abort unavailable")));
            return;
        }
        let selected = matches!(&message, Message::Transaction(r) if
            matches!(r.action, TransactionAction::Prepare { .. }) && !commit
            || matches!(r.action, TransactionAction::Decide { outcome: Outcome::Commit, .. }) && commit);
        let lose = selected && inject.swap(false, Ordering::AcqRel);
        service.dispatch(message, Box::new(move |reply| {
            if lose {
                assert!(matches!(&reply, Reply::Transaction(r) if r.result.is_ok()));
                respond(Reply::Error(Error::new(ErrorCode::Transport, "lost alias completion reply")));
            } else { respond(reply); }
        }));
    }).unwrap();
    let mut client = nodes[0].client(0, BTreeMap::from([(1, proxy.address().to_owned())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    let main = captured(tx.capture_catalog_view(scope()).unwrap());
    let aux = captured(tx.capture_catalog_view(other()).unwrap());
    assert_eq!(
        tx.admit_catalog_writer(&main, Mode::Shared).unwrap(),
        Admission::Admitted
    );
    assert_eq!(
        tx.admit_catalog_writer(&aux, Mode::Reserved).unwrap(),
        Admission::Admitted
    );
    for owner in 0..2 {
        tx.mutate_catalog_view(&main, &target(owner), Mutation::Put, b"db/a", b"saved-main")
            .unwrap();
        tx.mutate_catalog_view(
            &aux,
            &target(owner),
            Mutation::Put,
            b"other/a",
            b"saved-aux",
        )
        .unwrap();
    }
    assert_eq!(
        tx.admit_catalog_writer(&main, Mode::Reserved).unwrap(),
        Admission::Admitted
    );
    if exclude {
        assert_eq!(tx.exclude_catalog_alias_readers(&main).unwrap(),
            sto_core::protocol::reader_exclusion::Admission::Granted);
    }
    if connections {
        assert_eq!(tx.exclude_catalog_alias_connections(&main).unwrap(),
            sto_core::protocol::reader_exclusion::Admission::Granted);
    }
    let id = tx.id();
    assert_eq!(tx.commit().unwrap_err().code, ErrorCode::Unknown);
    assert!(!once.load(Ordering::Acquire));
    assert!(client.is_fenced());
    let expected = if commit {
        Outcome::Commit
    } else {
        Outcome::Abort
    };
    assert_eq!(
        nodes[0].store.journal.lookup(id).unwrap().unwrap().decision,
        Some(expected)
    );
    let entry = nodes[1].store.journal.lookup(id).unwrap().unwrap();
    assert_eq!(entry.unresolved(), !commit);
    let participant = entry.participant.unwrap();
    let writers = participant.saved_writers().unwrap().unwrap();
    assert_eq!(writers.as_slice().len(), 2);
    assert!(writers
        .as_slice()
        .iter()
        .all(|writer| writer.claim().mode == Mode::Reserved));
    for writer in writers.as_slice() {
        assert_eq!(writer.excludes_readers(), exclude && writer.claim().scope == scope());
        assert_eq!(writer.excludes_connections(), connections && writer.claim().scope == scope());
    }
    assert_eq!(nodes[1].store.writer_claims.registry.lock().readers.gate_count(),
        usize::from(exclude && !commit));
    assert_eq!(nodes[1].store.writer_claims.registry.lock().connections.gate_count(),
        usize::from(connections && !commit));
    let rows = participant.rows.unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows
        .iter()
        .all(|row| row.table == 1 && row.commit_time == rows[0].commit_time));
    assert_eq!(
        rows.iter()
            .map(|row| (row.key.as_slice(), row.value.as_deref()))
            .collect::<Vec<_>>(),
        vec![
            (b"db/a".as_slice(), Some(b"saved-main".as_slice())),
            (b"other/a".as_slice(), Some(b"saved-aux".as_slice()))
        ]
    );
    if commit {
        clean(&nodes);
        published(&nodes, b"db/a", Some(b"saved-main"));
        published(&nodes, b"other/a", Some(b"saved-aux"));
        // Resolving the old alias transaction must never replay over later data.
        publish_key(&nodes, b"db/a", b"later");
    } else {
        assert_eq!(
            nodes[1].store.writer_claims.registry.lock().writers.len(),
            2
        );
        let mut contender = nodes[0].client(3, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
        let mut next = contender
            .begin(nodes[0].store.clone(), &mut worker)
            .unwrap();
        assert_eq!(
            next.capture_catalog_read_view(scopes()).unwrap_err().code,
            ErrorCode::Busy
        );
        next.abort().unwrap();
    }
    unavailable.store(false, Ordering::Release);
    for _ in 0..2 {
        assert_eq!(
            crate::client::resolve_transaction(
                nodes[0].network.clone(),
                nodes[0].store.clone(),
                id,
                Duration::from_secs(5)
            )
            .unwrap(),
            expected
        );
    }
    published(
        &nodes,
        b"db/a",
        Some(if commit { b"later" } else { b"base" }),
    );
    published(
        &nodes,
        b"other/a",
        if commit { Some(b"saved-aux") } else { None },
    );
    clean(&nodes);
    proxy.shutdown();
}

#[test]
fn lost_alias_prepare_retains_canonical_redo_and_all_catalog_claims_until_abort() {
    lost_completion(false);
}
#[test]
fn lost_alias_commit_resolves_original_redo_without_replaying_private_operations() {
    lost_completion(true);
}

#[test]
fn lost_alias_mutation_reply_fences_the_original_attempt_without_replaying_the_operation() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = count.clone();
    let unavailable = Arc::new(AtomicBool::new(true));
    let blocked = unavailable.clone();
    let service = nodes[1].service.clone();
    let mut proxy = RpcServer::start(&nodes[1].network, "127.0.0.1:0", move |message, respond| {
        if blocked.load(Ordering::Acquire) && (
            matches!(&message, Message::Participant(r) if r.action == Action::Abort)
            || matches!(&message, Message::Transaction(r) if matches!(r.action, TransactionAction::Decide { outcome: Outcome::Abort, .. }))
        ) {
            respond(Reply::Error(Error::new(ErrorCode::Transport, "alias mutation cleanup unavailable")));
            return;
        }
        let lose = matches!(&message, Message::Participant(r) if matches!(&r.action,
            Action::CatalogView { operation: Operation::Mutate { .. }, .. }));
        if lose { seen.fetch_add(1, Ordering::AcqRel); }
        service.dispatch(message, Box::new(move |reply| {
            if lose {
                assert!(matches!(&reply, Reply::Participant(r) if r.result.is_ok()));
                respond(Reply::Error(Error::new(ErrorCode::Transport, "lost alias mutation reply")));
            } else { respond(reply); }
        }));
    }).unwrap();
    let mut client = nodes[0].client(0, BTreeMap::from([(1, proxy.address().to_owned())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    let alias = captured(tx.capture_catalog_view(scope()).unwrap());
    assert_eq!(
        tx.admit_catalog_writer(&alias, Mode::Shared).unwrap(),
        Admission::Admitted
    );
    let id = tx.id();
    tx.mutate_catalog_view(&alias, &target(0), Mutation::Put, b"db/a", b"private")
        .unwrap();
    for _ in 0..2 {
        assert_eq!(
            tx.mutate_catalog_view(&alias, &target(1), Mutation::Put, b"db/a", b"private")
                .unwrap_err()
                .code,
            ErrorCode::Transport
        );
    }
    assert_eq!(count.load(Ordering::Acquire), 1);
    assert_eq!(tx.abort().unwrap_err().code, ErrorCode::Unknown);
    assert!(client.is_fenced());
    assert_eq!(
        nodes[1].store.writer_claims.registry.lock().writers.len(),
        1
    );
    unavailable.store(false, Ordering::Release);
    assert_eq!(
        crate::client::resolve_transaction(
            nodes[0].network.clone(),
            nodes[0].store.clone(),
            id,
            Duration::from_secs(5)
        )
        .unwrap(),
        Outcome::Abort
    );
    published(&nodes, b"db/a", Some(b"base"));
    clean(&nodes);
    proxy.shutdown();
}

#[test]
fn alias_mutation_keeps_logical_table_mapping_and_reopens_canonical_journal_rows() {
    let disk = Disk::new();
    let masstree =
        std::env::var("MAKO_CATALOG_RECOVERY_ENGINE").is_ok_and(|engine| engine == "masstree");
    let key = TableKey {
        table: 51,
        warehouse: 0,
    };
    let node = Node::open_with_table(&disk.0, 0, true, masstree, key, 1);
    let target = Target {
        owner: 0,
        access: Access {
            table: key,
            route: None,
        },
        log_id: 1,
    };
    let mut client = node.client(0, BTreeMap::new());
    let mut worker = node.store.database.worker().unwrap();
    let mut tx = client.begin(node.store.clone(), &mut worker).unwrap();
    let scope = Scope::new(51, b"db/".to_vec()).unwrap();
    tx.capture_catalog_read_view(scope.clone().into()).unwrap();
    let view = captured(tx.capture_catalog_view(scope).unwrap());
    assert_eq!(
        tx.admit_catalog_writer(&view, Mode::Reserved).unwrap(),
        Admission::Admitted
    );
    tx.mutate_catalog_view(&view, &target, Mutation::Put, b"db/a", b"mapped")
        .unwrap();
    let id = tx.id();
    tx.commit().unwrap();
    let entry = node.store.journal.lookup(id).unwrap().unwrap();
    let participant = entry.participant.unwrap();
    assert_eq!(participant.rows.as_ref().unwrap()[0].table, 1);
    assert_eq!(
        participant.saved_writers().unwrap().unwrap().as_slice()[0]
            .claim()
            .scope
            .table(),
        51
    );
    drop(worker);
    drop(client);
    drop(node);
    let reopened = Node::open_with_table(&disk.0, 0, false, masstree, key, 1);
    let mut client = reopened.client(0, BTreeMap::new());
    let mut worker = reopened.store.database.worker().unwrap();
    let mut check = client.begin(reopened.store.clone(), &mut worker).unwrap();
    assert_eq!(
        check.get(&target, b"db/a").unwrap().as_deref(),
        Some(b"mapped".as_slice())
    );
    check.commit().unwrap();
    clean(&[reopened]);
}

#[test]
fn lost_alias_exclusive_prepare_retains_its_durable_gate_until_physical_abort() {
    lost_completion_with_exclusion(false, true);
}
#[test]
fn lost_alias_exclusive_commit_resolves_saved_catalog_flags_without_replaying_rows() {
    lost_completion_with_exclusion(true, true);
}

#[test]
fn lost_alias_connection_prepare_retains_both_durable_gates_until_physical_abort() {
    lost_completion_with_domains(false, true, true);
}
#[test]
fn lost_alias_connection_commit_resolves_both_saved_catalog_flags_without_replay() {
    lost_completion_with_domains(true, true, true);
}
