use super::*;
use crate::router::{Endpoint, Scope};

fn snapshot(metrics: &Metrics, endpoint: Endpoint) -> Document {
    let _scope = Scope::enter(endpoint);
    metrics.snapshot()
}

fn count(doc: &Document, name: &str) -> i64 {
    doc.get_i64(name).unwrap()
}

fn category(report: &Document, name: &str) -> Document {
    report
        .get_document("commitTypes")
        .unwrap()
        .get_document(name)
        .unwrap()
        .clone()
}

#[test]
fn remote_contacts_are_distinct_from_requests_and_local_participation() {
    let metrics = Metrics::default();
    let _listener = Scope::enter(Endpoint::SecondRouter);
    let mut transaction = metrics.start();
    transaction.contact(true);
    transaction.contact(true);
    transaction.idle();
    let from_router = metrics.snapshot();
    assert_eq!(count(&from_router, "totalContactedParticipants"), 1);
    assert_eq!(count(&from_router, "totalRequestsTargeted"), 2);
    assert_eq!(count(&from_router, "currentInactive"), 1);
    assert!(!from_router.contains_key("currentPrepared"));
    let member = snapshot(&metrics, Endpoint::Member);
    assert!(!member.contains_key("commitTypes"));
    assert_eq!(count(&member, "totalStarted"), 0);
    assert_eq!(
        count(&snapshot(&metrics, Endpoint::FirstRouter), "totalStarted"),
        0
    );
    transaction.activate();
    transaction.terminal(true, false, true);
    transaction.commit(false, Document::new());
    assert_eq!(
        count(&category(&metrics.snapshot(), "singleShard"), "successful"),
        1
    );
    assert_eq!(
        count(&snapshot(&metrics, Endpoint::Member), "totalCommitted"),
        0
    );
}

#[test]
fn a_local_member_can_join_after_the_first_statement() {
    let metrics = Metrics::default();
    let _listener = Scope::enter(Endpoint::FirstRouter);
    let mut transaction = metrics.start();
    transaction.contact(true);
    transaction.idle();
    transaction.activate();
    transaction.contact(false);
    transaction.contact(false);
    transaction.idle();
    let member = snapshot(&metrics, Endpoint::Member);
    assert_eq!(count(&member, "totalStarted"), 1);
    assert_eq!(count(&member, "currentInactive"), 1);
    transaction.activate();
    transaction.terminal(true, true, false);
    transaction.commit(true, doc! {"operationCount":1});
    let member = snapshot(&metrics, Endpoint::Member);
    assert_eq!(count(&member, "currentOpen"), 0);
    assert_eq!(count(&member, "totalCommitted"), 1);
    assert_eq!(count(&member, "totalPrepared"), 0);
    assert_eq!(count(&member, "transactionsCollectionWriteCount"), 1);
    let router = metrics.snapshot();
    assert_eq!(count(&router, "totalContactedParticipants"), 2);
    assert_eq!(count(&router, "totalParticipantsAtCommit"), 2);
    assert_eq!(
        count(&category(&router, "singleWriteShard"), "successful"),
        1
    );
}

#[test]
fn decision_failure_does_not_count_as_a_successful_prepare_commit() {
    let metrics = Metrics::default();
    {
        let _listener = Scope::enter(Endpoint::FirstRouter);
        let mut transaction = metrics.start();
        transaction.contact(false);
        transaction.contact(true);
        transaction.terminal(true, true, true);
        transaction.prepared();
        assert_eq!(
            count(&snapshot(&metrics, Endpoint::Member), "currentPrepared"),
            1
        );
    }
    let report = metrics.snapshot();
    assert_eq!(count(&report, "totalPrepared"), 1);
    assert_eq!(count(&report, "currentPrepared"), 0);
    assert_eq!(count(&report, "totalPreparedThenAborted"), 1);
    assert_eq!(count(&report, "totalPreparedThenCommitted"), 0);
    let router = snapshot(&metrics, Endpoint::FirstRouter);
    assert_eq!(count(&router, "totalAborted"), 1);
    let attempts = category(&router, "twoPhaseCommit");
    assert_eq!(count(&attempts, "initiated"), 1);
    assert_eq!(count(&attempts, "successful"), 0);
    assert_eq!(count(&attempts, "successfulDurationMicros"), 0);
}

#[test]
fn participant_keeps_a_prepared_view_until_resolution() {
    let metrics = Metrics::default();
    for commit in [true, false] {
        let mut participant = metrics.start();
        participant.idle();
        participant.prepared();
        let report = metrics.snapshot();
        assert_eq!(count(&report, "currentOpen"), 1);
        assert_eq!(count(&report, "currentInactive"), 1);
        assert_eq!(count(&report, "currentPrepared"), 1);
        if commit {
            participant.commit_prepared(Document::new());
        } else {
            drop(participant);
        }
        let report = metrics.snapshot();
        assert_eq!(count(&report, "currentPrepared"), 0);
        assert_eq!(count(&report, "currentOpen"), 0);
    }
    let report = metrics.snapshot();
    assert_eq!(count(&report, "totalPrepared"), 2);
    assert_eq!(count(&report, "totalPreparedThenCommitted"), 1);
    assert_eq!(count(&report, "totalPreparedThenAborted"), 1);
    assert_eq!(count(&report, "transactionsCollectionWriteCount"), 1);
}

#[test]
fn retry_does_not_reopen_the_transaction_or_recount_its_members() {
    let metrics = Metrics::default();
    let _listener = Scope::enter(Endpoint::FirstRouter);
    let mut txn = metrics.start();
    txn.contact(true);
    txn.terminal(true, false, true);
    txn.idle();
    txn.activate();
    txn.terminal(true, false, true);
    txn.commit(false, Document::new());
    let report = metrics.snapshot();
    assert_eq!(count(&report, "totalStarted"), 1);
    assert_eq!(count(&report, "totalParticipantsAtCommit"), 1);
    assert_eq!(count(&report, "totalCommitted"), 1);
    let attempts = category(&report, "singleShard");
    assert_eq!(count(&attempts, "initiated"), 2);
    assert_eq!(count(&attempts, "successful"), 1);
}
