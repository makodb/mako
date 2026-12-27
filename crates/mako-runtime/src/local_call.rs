//! Describe failed local and remote waits without retaining request keys or values.
use crate::wire::*;
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};
use sto_core::protocol::journal::TransactionId;

#[derive(Debug)]
pub(crate) struct Context {
    action: &'static str,
    transaction: Option<TransactionId>,
    sequence: Option<u64>,
}
impl Context {
    pub(crate) fn capture(message: &Message) -> Self {
        let mut context = Self {
            action: "",
            transaction: None,
            sequence: None,
        };
        context.action = match message {
            Message::Participant(request) => {
                context.transaction = Some(TransactionId {
                    coordinator: request.stream.node,
                    worker: request.stream.worker,
                    incarnation: request.identity.incarnation,
                    attempt: request.identity.attempt,
                });
                context.sequence = Some(request.identity.sequence);
                participant_action(&request.action)
            }
            Message::Transaction(request) => {
                context.transaction = Some(request.id);
                match request.action {
                    TransactionAction::Lock => "transaction.lock",
                    TransactionAction::LockReadView => "transaction.lock_read_view",
                    TransactionAction::Prepare(_) => "transaction.prepare",
                    TransactionAction::PrepareGateway { .. } => "transaction.prepare_gateway",
                    TransactionAction::Decide { .. } => "transaction.decide",
                }
            }
            Message::TransactionOutcome { transaction, .. } => {
                context.transaction = Some(transaction.id);
                "transaction.outcome"
            }
            Message::OpenStream { .. } => "open_stream",
            Message::ReplicaStatus => "replica_status",
            Message::Gateway(_) => "gateway",
            Message::Route(_) => "route",
            Message::Migration { .. } => "migration",
            Message::Checkpoint { .. } => "checkpoint",
            Message::Manager { .. } => "manager",
            Message::ShardRegistry { .. } => "shard_registry",
            Message::ShardReplication { .. } => "shard_replication",
            Message::ReadView(_) => "read_view",
            Message::ConnectionLease(_) => "connection_lease",
        };
        context
    }

    #[cfg(any(feature = "runtime-storage", test))]
    pub(crate) fn receive(
        self,
        receiver: &mpsc::Receiver<Reply>,
        timeout: Duration,
    ) -> Result<Reply> {
        let start = Instant::now();
        receiver.recv_timeout(timeout).map_err(|error| {
            let reason = match error {
                mpsc::RecvTimeoutError::Timeout => "local participant deadline elapsed",
                mpsc::RecvTimeoutError::Disconnected => "local participant reply channel disconnected",
            };
            Error::new(ErrorCode::Transport, format!(
                "{reason}; action={}; transaction={:?}; sequence={:?}; waited_ms={}; timeout_ms={}",
                self.action, self.transaction, self.sequence, start.elapsed().as_millis(), timeout.as_millis(),
            ))
        })
    }

    pub(crate) fn receive_remote(
        self,
        receiver: &mpsc::Receiver<Result<Reply>>,
        endpoint: &str,
        timeout: Duration,
        remaining: Duration,
    ) -> Result<Reply> {
        let start = Instant::now();
        receiver.recv_timeout(remaining).map_err(|error| {
            let reason = match error {
                mpsc::RecvTimeoutError::Timeout => "RPC deadline elapsed",
                mpsc::RecvTimeoutError::Disconnected => "RPC reply channel disconnected",
            };
            Error::new(ErrorCode::Transport, format!(
                "{reason}; action={}; transaction={:?}; sequence={:?}; endpoint={endpoint}; waited_ms={}; timeout_ms={}; remaining_ms={}",
                self.action, self.transaction, self.sequence, start.elapsed().as_millis(), timeout.as_millis(), remaining.as_millis(),
            ))
        })?
    }
}

fn participant_action(action: &Action) -> &'static str {
    match action {
        Action::ScanPage { .. } => "participant.scan_page",
        Action::Get { .. } => "participant.get",
        Action::Scan { .. } => "participant.scan",
        Action::Stage { .. } => "participant.stage",
        Action::Timestamp => "participant.timestamp",
        Action::Validate => "participant.validate",
        Action::Install { .. } => "participant.install",
        Action::Abort => "participant.abort",
        Action::Begin => "participant.begin",
        Action::CaptureReadView { .. } => "participant.capture_read_view",
        Action::CheckReadView { .. } => "participant.check_read_view",
        Action::Heartbeat { .. } => "participant.heartbeat",
        Action::ExportReadView { .. } => "participant.export_read_view",
        Action::AcquireWriter { .. } => "participant.acquire_writer",
        Action::CancelWriter { .. } => "participant.cancel_writer",
        Action::PromoteWriter { .. } => "participant.promote_writer",
        Action::ConfirmWriterPromotion { .. } => "participant.confirm_writer_promotion",
        Action::RevertWriterPromotion { .. } => "participant.revert_writer_promotion",
        Action::CaptureScopedReadView { .. } => "participant.capture_scoped_read_view",
        Action::ExcludeReaders { .. } => "participant.exclude_readers",
        Action::SnapshotGet { .. } => "participant.snapshot_get",
        Action::SnapshotScanPage { .. } => "participant.snapshot_scan_page",
        Action::ExportConnectionLease { .. } => "participant.export_connection_lease",
        Action::ExcludeConnections { .. } => "participant.exclude_connections",
        Action::CaptureCatalogReadView { .. } => "participant.capture_catalog_read_view",
        Action::PrepareCatalogExtension { .. } => "participant.prepare_catalog_extension",
        Action::ConfirmCatalogExtension { .. } => "participant.confirm_catalog_extension",
        Action::CancelCatalogExtension { .. } => "participant.cancel_catalog_extension",
        Action::CatalogView { operation, .. } => {
            use sto_core::protocol::catalog_view::Operation;
            match operation {
                Operation::Capture => "catalog_view.capture",
                Operation::Check => "catalog_view.check",
                Operation::Confirm => "catalog_view.confirm",
                Operation::Cancel => "catalog_view.cancel",
                Operation::Get { .. } => "catalog_view.get",
                Operation::ScanPage { .. } => "catalog_view.scan_page",
                Operation::StageWriter { .. } => "catalog_view.stage_writer",
                Operation::CheckWriter { .. } => "catalog_view.check_writer",
                Operation::ConfirmWriter { .. } => "catalog_view.confirm_writer",
                Operation::CancelWriter { .. } => "catalog_view.cancel_writer",
                Operation::Mutate { .. } => "catalog_view.mutate",
                Operation::Export => "catalog_view.export",
                Operation::ExcludeReaders { .. } => "catalog_view.exclude_readers",
                Operation::ExportConnection => "catalog_view.export_connection",
                Operation::ExcludeConnections { .. } => "catalog_view.exclude_connections",
                Operation::Snapshot => "catalog_view.snapshot",
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> Message {
        Message::Participant(Request {
            stream: Stream { node: 3, worker: 2 },
            identity: Identity {
                incarnation: 17,
                attempt: 4,
                sequence: 9,
                term: 1,
            },
            action: Action::Begin,
        })
    }

    #[test]
    fn timeout_retains_original_identity_and_does_not_consume_a_late_reply() {
        let (send, receive) = mpsc::sync_channel(1);
        let error = Context::capture(&request())
            .receive(&receive, Duration::ZERO)
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::Transport);
        assert!(error
            .message
            .starts_with("local participant deadline elapsed;"));
        for field in [
            "action=participant.begin",
            "coordinator: 3",
            "worker: 2",
            "incarnation: 17",
            "attempt: 4",
            "sequence=Some(9)",
            "timeout_ms=0",
        ] {
            assert!(error.message.contains(field), "{}", error.message);
        }
        send.send(Reply::OpenStream(Ok(23))).unwrap();
        assert!(matches!(receive.try_recv(), Ok(Reply::OpenStream(Ok(23)))));
    }

    #[test]
    fn sender_loss_is_reported_as_disconnection() {
        let (send, receive) = mpsc::sync_channel(1);
        drop(send);
        let error = Context::capture(&request())
            .receive(&receive, Duration::from_secs(1))
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::Transport);
        assert!(error
            .message
            .starts_with("local participant reply channel disconnected;"));
        assert!(!error.message.contains("deadline elapsed"));
    }

    #[test]
    fn a_received_error_keeps_its_original_code_and_message() {
        let (send, receive) = mpsc::sync_channel(1);
        send.send(Reply::Error(Error::new(
            ErrorCode::Conflict,
            "owned conflict",
        )))
        .unwrap();
        let reply = Context::capture(&request())
            .receive(&receive, Duration::ZERO)
            .unwrap();
        assert!(
            matches!(reply, Reply::Error(Error { code: ErrorCode::Conflict, message }) if message == "owned conflict")
        );
    }

    #[test]
    fn context_records_transaction_phase_without_copying_its_payload() {
        let id = TransactionId {
            coordinator: 5,
            worker: 6,
            incarnation: 7,
            attempt: 8,
        };
        let request = Message::Transaction(TransactionRequest {
            id,
            lease: 99,
            term: 1,
            action: TransactionAction::LockReadView,
        });
        let context = Context::capture(&request);
        assert_eq!(context.action, "transaction.lock_read_view");
        assert_eq!(context.transaction, Some(id));
        assert_eq!(context.sequence, None);
    }

    #[test]
    fn remote_sender_loss_is_not_reported_as_a_deadline() {
        let (send, receive) = mpsc::sync_channel(1);
        drop(send);
        let error = Context::capture(&request())
            .receive_remote(
                &receive,
                "127.0.0.1:1234",
                Duration::from_secs(2),
                Duration::from_secs(1),
            )
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::Transport);
        assert!(error.message.starts_with("RPC reply channel disconnected;"));
        assert!(!error.message.contains("deadline elapsed"));
        for field in [
            "action=participant.begin",
            "sequence=Some(9)",
            "endpoint=127.0.0.1:1234",
            "timeout_ms=2000",
            "remaining_ms=1000",
        ] {
            assert!(error.message.contains(field), "{error}");
        }
    }

    #[test]
    fn remote_timeout_omits_keys_and_does_not_consume_a_late_reply() {
        let mut request = request();
        let Message::Participant(ref mut participant) = request else {
            unreachable!()
        };
        participant.action = Action::Get {
            access: Access {
                table: TableKey {
                    table: 1,
                    warehouse: 0,
                },
                route: None,
            },
            key: b"private-sql-key".to_vec(),
        };
        let (send, receive) = mpsc::sync_channel(1);
        let error = Context::capture(&request)
            .receive_remote(&receive, "peer", Duration::from_secs(2), Duration::ZERO)
            .unwrap_err();
        assert!(error.message.starts_with("RPC deadline elapsed;"));
        assert!(error.message.contains("action=participant.get"));
        assert!(error.message.contains("incarnation: 17"));
        assert!(!error.message.contains("private-sql-key"));
        send.send(Ok(Reply::OpenStream(Ok(23)))).unwrap();
        assert!(matches!(
            receive.try_recv(),
            Ok(Ok(Reply::OpenStream(Ok(23))))
        ));
    }

    #[test]
    fn remote_reply_errors_keep_their_code_and_message() {
        let (send, receive) = mpsc::sync_channel(1);
        send.send(Err(Error::new(
            ErrorCode::Transport,
            "SRPC reply failed: 17",
        )))
        .unwrap();
        let error = Context::capture(&request())
            .receive_remote(&receive, "peer", Duration::ZERO, Duration::ZERO)
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::Transport);
        assert_eq!(error.message, "SRPC reply failed: 17");
    }
}
