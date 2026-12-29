use super::*;
use mako_rocksdb::{MembershipChange, PromotionLimits, ReplicaPeer, ReplicationOptions};

#[test]
fn promote_during_continuous_small_writes() {
    grow_while_writing(128);
}

#[test]
fn promote_during_continuous_megabyte_writes() {
    grow_while_writing(1 << 20);
}

fn grow_while_writing(size: usize) {
    let root = Directory::new();
    let ports = addresses(4);
    let exact = PromotionLimits {
        max_entries: 0,
        ..Default::default()
    };
    let start = |group_id, id| {
        let mut opts = options(false);
        opts.set_promotion_limits(exact);
        opts.set_replication(ReplicationOptions {
            group_id,
            replica_id: id,
            initial_voters: vec![1],
            peers: ports
                .chunks_exact(2)
                .enumerate()
                .map(|(i, pair)| ReplicaPeer {
                    id: i as u16 + 1,
                    raft_address: pair[0].clone(),
                    transaction_address: pair[1].clone(),
                })
                .collect(),
        })
        .unwrap();
        DB::open(&opts, root.0.join(format!("node-{id}"))).unwrap()
    };
    let timeout = Duration::from_secs(20);
    let first = start(87002, 1);
    first.wait_ready(timeout).unwrap();
    let initial = first.check_authority(timeout).unwrap();
    assert_eq!(initial.promotion, Some(exact));
    let added = first
        .change_membership(
            initial.term,
            initial.membership_index,
            MembershipChange::AddLearner(2),
            timeout,
        )
        .unwrap();
    assert_eq!(added.learners, [2]);
    assert!(added.learner_status[0].offline);
    let promote = |limit| {
        first.change_membership(
            added.term,
            added.membership_index,
            MembershipChange::Promote(2),
            limit,
        )
    };
    let started = Instant::now();
    let limit = Duration::from_millis(150);
    let error = promote(limit).unwrap_err();
    assert!(started.elapsed() >= limit);
    assert_eq!(error.kind(), ErrorKind::Busy, "{error}");
    for detail in [
        "entries",
        "bytes",
        "offline=true",
        "installing_snapshot=false",
    ] {
        assert!(error.to_string().contains(detail), "{error}");
    }
    first
        .set_promotion_limits(PromotionLimits::default())
        .unwrap();
    assert_eq!(
        first.replica_status().unwrap().promotion,
        Some(PromotionLimits::default())
    );

    let mut value = vec![42; size];
    let mut writes = 0_u64;
    let second = std::thread::scope(|scope| {
        // No sleep in the writer. Start the learner after the call is already
        // waiting, then keep writing through the switch to a two-voter quorum.
        let waiting = scope.spawn(|| promote(timeout));
        let mut write = || {
            writes += 1;
            value[..8].copy_from_slice(&writes.to_le_bytes());
            first.put(b"overwritten", &value).unwrap();
        };
        write();
        assert!(!waiting.is_finished());
        let opening = scope.spawn(|| start(added.group_id.unwrap(), 2));
        while !waiting.is_finished() {
            write();
        }
        let promoted = waiting.join().unwrap().unwrap();
        assert_eq!(promoted.voters, [1, 2]);
        assert!(promoted.learners.is_empty() && promoted.learner_status.is_empty());
        for _ in 0..5 {
            write();
        }
        opening.join().unwrap()
    });
    assert!(writes > 6);
    assert_eq!(first.get(b"overwritten").unwrap(), Some(value.clone()));
    let current = first.check_authority(timeout).unwrap();
    let deadline = Instant::now() + timeout;
    while second.replica_status().unwrap().applied_index < current.committed_index {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    // Only a leader can serve the read. Self-removal may lose its reply,
    // so check the committed configuration and the last row on the survivor.
    if let Err(e) = first.change_membership(
        current.term,
        current.membership_index,
        MembershipChange::Remove(1),
        timeout,
    ) {
        assert_eq!(e.kind(), ErrorKind::Incomplete, "{e}");
    }
    second.wait_ready(timeout).unwrap();
    assert_eq!(second.replica_status().unwrap().voters, [2]);
    assert_eq!(second.get(b"overwritten").unwrap(), Some(value));
}
