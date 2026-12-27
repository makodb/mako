//! Checks at the Cargo/Verus boundary using production types and dispatch.
use super::*;

#[test]
fn prefix_scan_includes_exactly_matching_keys() {
    let mut keys = vec![Vec::new()];
    for a in [0, 1, 254, 255] {
        keys.push(vec![a]);
        for b in [0, 1, 254, 255] {
            keys.push(vec![a, b]);
            for c in [0, 1, 254, 255] {
                keys.push(vec![a, b, c]);
            }
        }
    }
    for prefix in &keys {
        let upper = verified::upper_bound(prefix.clone());
        for key in &keys {
            assert_eq!(
                key >= prefix && upper.as_ref().is_none_or(|bound| key < bound),
                key.starts_with(prefix),
                "key {key:?}, prefix {prefix:?}, upper {upper:?}"
            );
        }
    }
}

#[test]
fn successor_binds_all_or_preserves_every_old_mark() {
    let mut marks = vec![(3, Some(1)), (5, Some(2)), (8, None)];
    let initial = marks.clone();
    assert!(!verified::bind_marks(&mut marks, &[11, 12]));
    assert_eq!(marks, initial);
    assert!(verified::bind_marks(&mut marks, &[11, 12, 13]));
    assert_eq!(verified::earliest(&marks), Some(11));
    assert_eq!(verified::select_mark(&marks, 2, false), None);
    let (length, token) = verified::select_mark(&marks, 5, true).unwrap();
    assert_eq!(token, Some(12));
    marks.truncate(length);
    assert_eq!(verified::select_mark(&marks, 8, true), None);
    assert_eq!(verified::select_mark(&marks, 5, false), Some((1, Some(12))));
    let mut counter = u64::MAX - 1;
    assert_eq!(verified::advance(&mut counter), Some(u64::MAX));
    assert_eq!(verified::advance(&mut counter), None);
    assert_eq!(counter, u64::MAX);
}

#[test]
fn nested_cleanup_preserves_the_first_terminal_attempt() {
    for kind in [ErrorKind::UnknownCommit, ErrorKind::CommittedFailure] {
        let id = TransactionId {
            coordinator: 2,
            worker: 3,
            incarnation: 4,
            attempt: 5,
        };
        let first = Error::new(kind, "operation").with_transaction(id);
        let cleanup = Error::new(ErrorKind::UnknownCommit, "cleanup")
            .with_transaction(TransactionId { attempt: 6, ..id });
        let mut state = State::default();
        state.storage_error(&mako_sql_storage::Error::Cleanup {
            operation: Box::new(mako_sql_storage::Error::Backend(Failure::Kv(first.clone()))),
            cleanup: Box::new(mako_sql_storage::Error::Backend(Failure::Kv(cleanup))),
        });
        assert!(state.healthy().is_err());
        state.error(&Error::new(ErrorKind::TryAgain, "secondary error"));
        assert_eq!(state.last_error, Some(first));
    }
}
