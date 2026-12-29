//! Submit a first empty vote with the engine reservation a real participant
//! holds. Retries of a saved vote go straight to the journal in the tests.
use mako_runtime::storage::Store;
use sto_core::protocol::journal::{Entry, Record};

pub(super) fn apply(store: &Store, record: &Record) -> Entry {
    let Record::Prepare {
        transaction, rows, ..
    } = record
    else {
        return store.journal.apply(record).unwrap();
    };
    let mut worker = store.database.worker().unwrap();
    let mut participant = worker.begin_participant(0).unwrap();
    participant.lock().unwrap();
    participant.validate().unwrap();
    let frozen = participant
        .prepared_rows_for(transaction.id, transaction.commit_time)
        .unwrap();
    assert!(frozen.is_empty());
    assert_eq!(&frozen, rows);
    let saved = store.journal.apply(record).unwrap();
    participant.retain();
    saved
}
