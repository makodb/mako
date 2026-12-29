use super::*;
use crate::{
    manager::{
        self,
        registry::{Action, Change, Receipt},
    },
    wire::{self, Error, ErrorCode, Message, Reply},
};
use std::sync::{atomic::AtomicUsize, Mutex};
fn cli(args: &[&str]) -> Cli {
    Cli::try_parse_from(std::iter::once("mako_admin").chain(args.iter().copied())).unwrap()
}
#[test]
fn parser_and_script_boundaries() {
    Cli::command().debug_assert();
    assert!(Cli::try_parse_from(["mako_admin", "--timeout-ms", "0", "status"]).is_err());
    let base = cli(&[
        "--cluster",
        "a",
        "-e",
        "localhost:9000",
        "--format",
        "jsonl",
    ]);
    let parsed = shell::parse(
        &base,
        "migration begin 'table with spaces' '' inf 0 1 --request-id 3:4",
    )
    .unwrap()
    .unwrap();
    assert_eq!(parsed.cluster.as_deref(), Some("a"));
    assert!(
        matches!(parsed.action,Some(Command::Migration(Migration::Begin{table,lo_hex,..}))if table=="table with spaces" && lo_hex.is_empty())
    );
    assert!(shell::parse(&base, "status 'bad").is_err());
    assert!(shell::parse(&base, "shell").is_err());
    assert!(shell::parse(&base, "# comment").unwrap().is_none());
    let bad = cli(&[
        "--watch-ms",
        "50",
        "shard",
        "drain",
        "1",
        "--request-id",
        "1:1",
    ]);
    assert!(validate(&bad, bad.action.as_ref().unwrap()).is_err());
}
#[test]
fn profile_roundtrip_and_precedence() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("profiles.json");
    let mut base = cli(&["config", "list"]);
    base.config = Some(path.clone());
    let set = Command::Config(args::Config::Set {
        name: "dev".into(),
        cluster: "first".into(),
        endpoints: vec!["localhost:9000".into()],
        timeout_ms: 500,
    });
    execute::local(&base, &set).unwrap().unwrap();
    let p = profiles::resolve(&base).unwrap();
    assert_eq!(p.cluster, "first");
    assert_eq!(p.timeout_ms, 500);
    base.cluster = Some("override".into());
    base.timeout_ms = Some(17);
    let p = profiles::resolve(&base).unwrap();
    assert_eq!(p.cluster, "override");
    assert_eq!(p.timeout_ms, 17);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    std::fs::write(path, r#"{"current":"missing","contexts":{}}"#).unwrap();
    assert!(profiles::resolve(&base).is_err());
}
#[test]
fn structured_output_and_csv_escape() {
    let result = Ok(serde_json::json!({"shards":[{"name":"a,b\"c","value":"\u{1b}[31m"}]}));
    let record = output::envelope("test", &result, 9);
    let mut out = Vec::new();
    output::render(&mut out, Format::Jsonl, &record).unwrap();
    assert_eq!(out.iter().filter(|b| **b == b'\n').count(), 1);
    assert_eq!(serde_json::from_slice::<Value>(&out).unwrap()["ok"], true);
    out.clear();
    output::render(&mut out, Format::Csv, &record).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("\"a,b\"\"c\""));
    assert!(!text.contains('\x1b'));
}
struct Retry {
    calls: Mutex<Vec<Vec<u8>>>,
    step: AtomicUsize,
    receipt: Receipt,
    always_lose: bool,
}
impl Transport for Retry {
    fn call(&self, _: &str, message: Message, _: Duration) -> wire::Result<Reply> {
        self.calls.lock().unwrap().push(wire::encode(&message)?);
        let step = self.step.fetch_add(1, Ordering::Relaxed);
        if self.always_lose || step == 0 {
            return Err(Error::new(ErrorCode::Transport, "lost reply after commit"));
        }
        Ok(Reply::Migration {
            status: 0,
            payload: wire::encode(&self.receipt)?,
        })
    }
}
fn receipt() -> Receipt {
    Receipt {
        request: Change {
            client: 7,
            sequence: 3,
            expected_version: 12,
            action: Action::Drain(2),
        },
        version: 13,
        complete: false,
        promotion: Default::default(),
        quorum: None,
    }
}
#[test]
fn lost_mutation_reply_replays_identical_cas_and_nonce() {
    let transport = Retry {
        calls: Mutex::default(),
        step: AtomicUsize::new(0),
        receipt: receipt(),
        always_lose: false,
    };
    let profile = profiles::Profile {
        cluster: "test".into(),
        endpoints: vec!["localhost:1".into(), "localhost:2".into()],
        timeout_ms: 300,
        format: Format::Json,
    };
    let client = connection::Client::new(&profile, &transport);
    let bytes = client
        .call(
            manager::registry::CHANGE,
            wire::encode(&receipt().request).unwrap(),
            true,
        )
        .unwrap();
    assert_eq!(wire::decode::<Receipt>(&bytes).unwrap(), receipt());
    let calls = transport.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0], calls[1]);
}
#[test]
fn lost_reply_never_reports_clean_abort_or_rebases() {
    let transport = Retry {
        calls: Mutex::default(),
        step: AtomicUsize::new(0),
        receipt: receipt(),
        always_lose: true,
    };
    let profile = profiles::Profile {
        cluster: "test".into(),
        endpoints: vec!["localhost:1".into()],
        timeout_ms: 5,
        format: Format::Json,
    };
    let start = Instant::now();
    let client = connection::Client::new(&profile, &transport);
    let error = client
        .call(
            manager::registry::CHANGE,
            wire::encode(&receipt().request).unwrap(),
            true,
        )
        .unwrap_err();
    assert_eq!(error.exit, 5);
    assert!(start.elapsed() < Duration::from_secs(1));
}
#[test]
fn legacy_registry_and_membership_remain_compatible() {
    let (args, style) = legacy::normalize(
        [
            "mako_admin",
            "membership",
            "localhost:9",
            "intent.json",
            "--cluster",
            "dev",
        ]
        .map(String::from)
        .to_vec(),
    );
    assert!(style == legacy::Style::Json);
    let parsed = Cli::try_parse_from(args).unwrap();
    assert_eq!(parsed.cluster.as_deref(), Some("dev"));
    assert!(matches!(
        parsed.action,
        Some(Command::Request(Request::Apply { .. }))
    ));
}

#[test]
fn compare_and_swap_rejection_is_not_retried() {
    struct Reject(AtomicUsize);
    impl Transport for Reject {
        fn call(&self, _: &str, _: Message, _: Duration) -> wire::Result<Reply> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(Reply::Error(Error::new(
                ErrorCode::RouteChanged,
                "stale registry version",
            )))
        }
    }
    let transport = Reject(AtomicUsize::new(0));
    let profile = profiles::Profile {
        cluster: "test".into(),
        endpoints: vec!["127.0.0.1:1".into()],
        timeout_ms: 500,
        format: Format::Json,
    };
    let error = connection::Client::new(&profile, &transport)
        .call(
            manager::registry::CHANGE,
            wire::encode(&receipt().request).unwrap(),
            true,
        )
        .unwrap_err();
    assert_eq!(error.exit, 4);
    assert_eq!(transport.0.load(Ordering::Relaxed), 1);
}
#[test]
fn tabular_health_includes_data_shard_failures() {
    let data = serde_json::json!({"endpoints":[{"ready":true}],"shards":[{"owner":4,"error":"missing leader"}]});
    let mut output = Vec::new();
    output::render(&mut output, Format::Table, &data).unwrap();
    let text = String::from_utf8(output).unwrap();
    assert!(text.contains("missing leader"));
    assert!(text.contains("ready"));
}

#[test]
fn replica_commands_preserve_registry_and_raft_cas() {
    struct Backend {
        actions: Mutex<Vec<Change>>,
    }
    impl Transport for Backend {
        fn call(&self, _: &str, message: Message, _: Duration) -> wire::Result<Reply> {
            let Message::Manager {
                operation, payload, ..
            } = message
            else {
                panic!("manager RPC");
            };
            let payload = match operation {
                manager::registry::REGISTRY => wire::encode(&manager::registry::Registry {
                    version: 12,
                    next_id: 3,
                    shards: Default::default(),
                    receipts: Default::default(),
                })?,
                manager::registry::REPLICATION => {
                    assert_eq!(wire::decode::<u32>(&payload)?, 2);
                    wire::encode(&crate::replication::Report {
                        group: 23,
                        index: 17,
                        membership_confirmed: 0,
                        membership_confirmation_index: 17,
                        voters: vec![],
                        learners: vec![],
                        removed: vec![],
                        promotion: Default::default(),
                        learner_status: vec![],
                    })?
                }
                manager::registry::CHANGE => {
                    let request: Change = wire::decode(&payload)?;
                    self.actions.lock().unwrap().push(request.clone());
                    wire::encode(&Receipt {
                        request,
                        version: 13,
                        complete: true,
                        promotion: Default::default(),
                        quorum: None,
                    })?
                }
                _ => panic!("unexpected operation"),
            };
            Ok(Reply::Migration { status: 0, payload })
        }
    }
    let transport = Backend {
        actions: Mutex::default(),
    };
    let profile = profiles::Profile {
        cluster: "test".into(),
        endpoints: vec!["127.0.0.1:1".into()],
        timeout_ms: 500,
        format: Format::Json,
    };
    for words in [
        vec![
            "replica",
            "add-learner",
            "2",
            "9",
            "127.0.0.1:0008",
            "127.0.0.1:0009",
            "--request-id",
            "1:1",
        ],
        vec!["replica", "promote", "2", "9", "--request-id", "1:2"],
        vec!["replica", "remove", "2", "9", "--request-id", "1:3"],
    ] {
        let parsed = cli(&words);
        execute::run(
            &connection::Client::new(&profile, &transport),
            &parsed,
            parsed.action.as_ref().unwrap(),
        )
        .unwrap();
    }
    for bad in [
        "localhost:8",
        "[::1]:8",
        "0.0.0.0:8",
        "224.0.0.1:8",
        "127.0.0.1:09",
    ] {
        let parsed = cli(&[
            "replica",
            "add-learner",
            "2",
            "9",
            bad,
            "127.0.0.1:9",
            "--request-id",
            "1:4",
        ]);
        let error = execute::run(
            &connection::Client::new(&profile, &transport),
            &parsed,
            parsed.action.as_ref().unwrap(),
        )
        .unwrap_err();
        assert_eq!(error.exit, 2, "{error:?}");
    }
    let actions = transport.actions.lock().unwrap();
    assert_eq!(actions.len(), 3);
    assert!(matches!(
        &actions[0].action,
        Action::Replica { change: crate::replication::ReplicaChange::AddLearner { raft, endpoint, .. }, .. }
            if raft == "127.0.0.1:8" && endpoint == "127.0.0.1:9"
    ));
    for (i, request) in actions.iter().enumerate() {
        assert_eq!(request.expected_version, 12);
        assert_eq!((request.client, request.sequence), (1, i as u64 + 1));
        assert!(matches!(
            request.action,
            Action::Replica {
                id: 2,
                expected_index: 17,
                ..
            }
        ));
    }
    assert!(matches!(
        actions[0].action,
        Action::Replica {
            change: crate::replication::ReplicaChange::AddLearner { id: 9, .. },
            ..
        }
    ));
    assert!(matches!(
        actions[1].action,
        Action::Replica {
            change: crate::replication::ReplicaChange::Promote(9),
            ..
        }
    ));
    assert!(matches!(
        actions[2].action,
        Action::Replica {
            change: crate::replication::ReplicaChange::Remove(9),
            ..
        }
    ));
}

#[test]
fn output_cannot_destroy_an_existing_request_or_alias() {
    let root = tempfile::tempdir().unwrap();
    let request = root.path().join("request.json");
    std::fs::write(&request, b"durable intent").unwrap();
    assert!(output::create_file(&request).is_err());
    let alias = root.path().join("alias.json");
    std::fs::hard_link(&request, &alias).unwrap();
    assert!(output::create_file(&alias).is_err());
    #[cfg(unix)]
    {
        let link = root.path().join("symlink.json");
        std::os::unix::fs::symlink(&request, &link).unwrap();
        assert!(output::create_file(&link).is_err());
    }
    assert_eq!(std::fs::read(request).unwrap(), b"durable intent");
}

#[test]
fn explicit_script_context_selects_its_own_connection() {
    let parent = cli(&[
        "--cluster",
        "parent",
        "--endpoint",
        "127.0.0.1:1",
        "--context",
        "parent",
    ]);
    let selected = shell::parse(&parent, "--context production status")
        .unwrap()
        .unwrap();
    assert!(selected.endpoints.is_empty());
    assert!(selected.cluster.is_none());
    assert_eq!(selected.context.as_deref(), Some("production"));
    let selected = shell::parse(&parent, "--config another.json status")
        .unwrap()
        .unwrap();
    assert!(selected.endpoints.is_empty());
    assert!(selected.context.is_none());
    let inherited = shell::parse(&parent, "status").unwrap().unwrap();
    assert_eq!(inherited.cluster.as_deref(), Some("parent"));
}

#[test]
fn a_mismatched_or_stale_receipt_preserves_uncertainty_and_exact_intent() {
    struct WrongReceipt(Receipt);
    impl Transport for WrongReceipt {
        fn call(&self, _: &str, _: Message, _: Duration) -> wire::Result<Reply> {
            Ok(Reply::Migration {
                status: 0,
                payload: wire::encode(&self.0)?,
            })
        }
    }
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("request.json");
    std::fs::write(&path, serde_json::to_vec(&receipt().request).unwrap()).unwrap();
    let cli = cli(&["request", "apply", path.to_str().unwrap()]);
    let profile = profiles::Profile {
        cluster: "test".into(),
        endpoints: vec!["127.0.0.1:1".into()],
        timeout_ms: 500,
        format: Format::Json,
    };
    let mut wrong_nonce = receipt();
    wrong_nonce.request.sequence += 1;
    let mut wrong_version = receipt();
    wrong_version.version = wrong_version.request.expected_version;
    let mut wrong_action = receipt();
    wrong_action.request.action = Action::Remove(2);
    for response in [wrong_nonce, wrong_version, wrong_action] {
        let backend = WrongReceipt(response);
        let client = connection::Client::new(&profile, &backend);
        let error = execute::run(&client, &cli, cli.action.as_ref().unwrap()).unwrap_err();
        assert_eq!(error.exit, 5);
        assert_eq!(
            error.data.unwrap()["retry"]["request"]["Registry"]["sequence"],
            3
        );
    }
}

#[test]
fn manager_status_rejects_another_cluster_or_unknown_api() {
    struct WrongStatus {
        cluster: &'static str,
        version: u32,
    }
    impl Transport for WrongStatus {
        fn call(&self, _: &str, _: Message, _: Duration) -> wire::Result<Reply> {
            let status = manager::inspection::Status {
                api_version: self.version,
                version: "test".into(),
                cluster: self.cluster.into(),
                mode: "local".into(),
                replica_id: None,
                group: None,
                leader: Some(0),
                is_leader: true,
                term: 1,
                ready: true,
                healthy: true,
                contact_age_ms: None,
                stalled: None,
                uptime_ms: 1,
                committed_index: 1,
                applied_index: 1,
                metadata_revision: 1,
                registry_version: 1,
                shards: 1,
                pending_requests: 0,
                failure: None,
            };
            Ok(Reply::Migration {
                status: 0,
                payload: wire::encode(&status)?,
            })
        }
    }
    let cli = cli(&["status"]);
    let profile = profiles::Profile {
        cluster: "correct".into(),
        endpoints: vec!["127.0.0.1:1".into()],
        timeout_ms: 500,
        format: Format::Json,
    };
    for backend in [
        WrongStatus {
            cluster: "wrong",
            version: 1,
        },
        WrongStatus {
            cluster: "correct",
            version: 2,
        },
    ] {
        let error = execute::run(
            &connection::Client::new(&profile, &backend),
            &cli,
            cli.action.as_ref().unwrap(),
        )
        .unwrap_err();
        assert_eq!(error.exit, 3);
        assert!(error.data.unwrap()["endpoints"][0]["error"]
            .as_str()
            .unwrap()
            .contains("does not match"));
    }
}

#[test]
fn command_strings_can_begin_with_connection_options() {
    let parsed = cli(&["-c", "--context production status"]);
    assert_eq!(parsed.commands, vec!["--context production status"]);
}
