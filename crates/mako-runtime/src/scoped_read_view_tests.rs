use super::*;
use sto_core::protocol::write_reservations::Scope;

fn capture(f: &Fixture, lease: u64, sequence: u64, prefix: &[u8]) {
    assert_eq!(
        f.op(
            lease,
            sequence,
            Action::CaptureScopedReadView {
                owner: 0,
                scope: Scope::new(1, prefix.to_vec()).unwrap(),
            }
        ),
        Value::Done
    );
}
fn completed(f: &Fixture) -> Id {
    let lease = f.open(47);
    capture(f, lease, 1, b"a");
    let Value::OwnedReadView(id) = f.op(lease, 2, Action::ExportReadView { owner: 0 }) else {
        panic!("export")
    };
    f.op(lease, 3, Action::Abort);
    assert_eq!(f.store.writer_claims.reader_count(), 1);
    id
}
pub(super) fn raw(f: &Fixture, lease: u64, sequence: u64, action: Action) -> Result<Value> {
    let Reply::Participant(reply) = f.call(Message::Participant(Request {
        stream: stream(),
        identity: Identity {
            incarnation: lease,
            attempt: 1,
            sequence,
            term: 0,
        },
        action,
    })) else {
        panic!("participant response")
    };
    reply.result
}

#[test]
fn duplicate_capture_shares_one_claim_through_export_and_abort() {
    let f = Fixture::new();
    let lease = f.open(47);
    capture(&f, lease, 1, b"a");
    capture(&f, lease, 2, b"a");
    assert_eq!(f.store.writer_claims.reader_count(), 1);
    let Value::OwnedReadView(id) = f.op(lease, 3, Action::ExportReadView { owner: 0 }) else {
        panic!("export")
    };
    f.op(lease, 4, Action::Abort);
    assert_eq!(f.store.writer_claims.reader_count(), 1);
    assert!(matches!(
        f.view(
            id,
            ReadViewAction::Get {
                access: access(),
                key: b"a".to_vec()
            }
        )
        .unwrap(),
        ReadViewValue::Point { value: Some(_), .. }
    ));
    f.view(id, ReadViewAction::Close).unwrap();
    assert_eq!(f.store.writer_claims.reader_count(), 0);
    f.cleanup();
}

#[test]
fn close_keeps_borrowed_view_claim_until_its_last_user_finishes() {
    let f = Fixture::new();
    let id = completed(&f);
    let borrowed = f.store.read_views.get(id).unwrap();
    f.view(id, ReadViewAction::Close).unwrap();
    assert!(f.store.read_views.get(id).is_err());
    assert_eq!(f.store.writer_claims.reader_count(), 1);
    let table = f.store.table(access().table).unwrap();
    assert_eq!(
        borrowed
            .native
            .get(&table.tree, b"a")
            .unwrap()
            .value
            .unwrap(),
        b"old-a"
    );
    borrowed
        .reader
        .as_ref()
        .unwrap()
        .check(&borrowed.protection)
        .unwrap();
    drop(borrowed);
    assert_eq!(f.store.writer_claims.reader_count(), 0);
    f.cleanup();
}

#[test]
fn expiry_keeps_borrowed_view_claim_until_its_last_user_finishes() {
    let f = Fixture::new();
    let id = completed(&f);
    let borrowed = f.store.read_views.get(id).unwrap();
    f.elapse(LEASE_MILLIS + 1);
    f.store.read_views.sweep().unwrap();
    assert!(f.view(id, ReadViewAction::Check).is_err());
    assert_eq!(f.store.writer_claims.reader_count(), 1);
    drop(borrowed);
    assert_eq!(f.store.writer_claims.reader_count(), 0);
    f.cleanup();
}

#[test]
fn exported_scope_checks_points_and_ranges_without_destroying_the_view() {
    let f = Fixture::new();
    let id = completed(&f);
    assert_eq!(
        f.view(
            id,
            ReadViewAction::Get {
                access: access(),
                key: b"b".to_vec()
            }
        )
        .unwrap_err()
        .code,
        ErrorCode::Invalid
    );
    for (lower, upper, valid) in [
        (
            Bound::Included(b"a".to_vec()),
            Bound::Excluded(b"b".to_vec()),
            true,
        ),
        (
            Bound::Included(b"a".to_vec()),
            Bound::Included(b"b".to_vec()),
            false,
        ),
        (Bound::Unbounded, Bound::Excluded(b"b".to_vec()), false),
        (Bound::Included(b"a".to_vec()), Bound::Unbounded, false),
    ] {
        let result = f.view(
            id,
            ReadViewAction::Scan {
                access: access(),
                lower,
                upper,
                reverse: false,
                limit: 2,
            },
        );
        assert_eq!(result.is_ok(), valid);
    }
    f.view(id, ReadViewAction::Check).unwrap();
    assert_eq!(f.store.writer_claims.reader_count(), 1);
    f.view(id, ReadViewAction::Close).unwrap();
    f.cleanup();
}

#[test]
fn changed_scope_aborts_the_original_participant_without_leaking_its_reader() {
    let f = Fixture::new();
    let lease = f.open(47);
    capture(&f, lease, 1, b"a");
    assert_eq!(
        raw(
            &f,
            lease,
            2,
            Action::CaptureScopedReadView {
                owner: 0,
                scope: Scope::new(1, b"b".to_vec()).unwrap()
            }
        )
        .unwrap_err()
        .code,
        ErrorCode::Invalid
    );
    assert_eq!(f.store.writer_claims.reader_count(), 0);
    f.cleanup();
}

#[test]
fn an_untracked_capture_cannot_be_relabelled_as_a_scoped_reader() {
    let f = Fixture::new();
    let lease = f.open(47);
    f.op(lease, 1, Action::CaptureReadView { owner: 0 });
    assert_eq!(
        raw(
            &f,
            lease,
            2,
            Action::CaptureScopedReadView {
                owner: 0,
                scope: Scope::new(1, b"a".to_vec()).unwrap()
            }
        )
        .unwrap_err()
        .code,
        ErrorCode::Invalid
    );
    assert_eq!(f.store.writer_claims.reader_count(), 0);
    f.cleanup();
}

#[test]
fn recovery_waits_for_borrowers_after_closing_old_exports() {
    let f = Fixture::new();
    let id = completed(&f);
    let borrowed = f.store.read_views.get(id).unwrap();
    f.store.writer_claims.begin_recovery().unwrap();
    assert!(f.view(id, ReadViewAction::Check).is_err());
    assert!(borrowed
        .reader
        .as_ref()
        .unwrap()
        .check(&borrowed.protection)
        .is_err());
    f.view(id, ReadViewAction::Close).unwrap();
    assert!(f.store.writer_claims.finish_recovery().is_err());
    assert_eq!(f.store.writer_claims.reader_count(), 1);
    drop(borrowed);
    f.store.writer_claims.finish_recovery().unwrap();
    assert_eq!(f.store.writer_claims.reader_count(), 0);
    f.cleanup();
}

#[test]
fn a_scoped_reader_cannot_admit_a_writer_for_another_prefix() {
    let f = Fixture::new();
    let lease = f.open(47);
    capture(&f, lease, 1, b"a");
    assert_eq!(
        raw(
            &f,
            lease,
            2,
            Action::AcquireWriter {
                owner: 0,
                claim: sto_core::protocol::write_reservations::Claim {
                    scope: Scope::new(1, b"b".to_vec()).unwrap(),
                    mode: sto_core::protocol::write_reservations::Mode::Shared,
                },
            }
        )
        .unwrap_err()
        .code,
        ErrorCode::Invalid
    );
    assert_eq!(f.store.writer_claims.reader_count(), 0);
    f.cleanup();
}

#[test]
fn locking_ends_participant_reader_ownership_but_keeps_exported_borrowers() {
    for export in [false, true] {
        let f = Fixture::new();
        let lease = f.open(47);
        capture(&f, lease, 1, b"a");
        let view = if export {
            let Value::OwnedReadView(id) = f.op(lease, 2, Action::ExportReadView { owner: 0 })
            else {
                panic!("export")
            };
            Some(id)
        } else {
            None
        };
        let id = TransactionId {
            coordinator: 0,
            worker: 0,
            incarnation: 47,
            attempt: 1,
        };
        f.tx(id, lease, TransactionAction::Lock);
        assert_eq!(f.store.writer_claims.reader_count(), usize::from(export));
        assert_eq!(
            raw(
                &f,
                lease,
                if export { 3 } else { 2 },
                Action::Get {
                    access: access(),
                    key: b"a".to_vec()
                }
            )
            .unwrap_err()
            .code,
            ErrorCode::Busy
        );
        f.store.writer_claims.begin_recovery().unwrap();
        assert_eq!(f.store.writer_claims.finish_recovery().is_ok(), !export);
        f.op(lease, if export { 3 } else { 2 }, Action::Abort);
        if let Some(view) = view {
            f.view(view, ReadViewAction::Close).unwrap();
        }
        f.store.writer_claims.finish_recovery().unwrap();
        assert_eq!(f.store.writer_claims.reader_count(), 0);
        f.cleanup();
    }
}
