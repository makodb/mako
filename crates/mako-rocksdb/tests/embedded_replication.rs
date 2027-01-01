//! Every child is an application linking the public DB API, not mako_node.
use mako_rocksdb::{
    ErrorKind, HistoryOptions, HistoryStatus, HistoryWindow, MakoTimestamp, MembershipChange,
    Options, ReplicaPeer, ReplicaStatus, ReplicationOptions, DB,
};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(60);

fn status_reply(result: mako_rocksdb::Result<ReplicaStatus>) -> Value {
    let s = match result {
        Ok(status) => status,
        Err(e) => return json!({"ok":false, "error":e.to_string()}),
    };
    #[cfg(feature = "native-fixtures")]
    let last_log = Some(s.last_log_index);
    #[cfg(not(feature = "native-fixtures"))]
    let last_log = None::<u64>;
    json!({"ok": true, "healthy": s.healthy, "serving": s.serving,
        "leader": s.leader_id, "term": s.term, "last_log": last_log,
        "commit": s.committed_index, "applied": s.applied_index,
        "node": s.replica_id, "age_ms": s.contact_age_ms, "stalled": s.stalled,
        "awaiting_snapshot": s.awaiting_snapshot, "checkpoint": s.checkpoint_index,
        "membership": s.membership_index, "peer_errors": s.peer_errors,
        "voters": s.voters, "learners": s.learners, "removed": s.removed})
}

fn read_error(stage: &str, error: mako_rocksdb::Error) -> Value {
    json!({"ok":false, "stage":stage, "kind":format!("{:?}", error.kind()),
        "error":error.to_string()})
}

fn point_reply(result: mako_rocksdb::Result<Option<Vec<u8>>>) -> Value {
    match result {
        Ok(value) => json!({"ok":true, "value":value}),
        Err(e) => read_error("get", e),
    }
}

#[test]
fn linked_replica_child() {
    let Ok(path) = std::env::var("MAKO_EMBEDDED_PATH") else {
        return;
    };
    let id = std::env::var("MAKO_EMBEDDED_ID").unwrap().parse().unwrap();
    let ports: Vec<u16> =
        serde_json::from_str(&std::env::var("MAKO_EMBEDDED_PORTS").unwrap()).unwrap();
    let mut options = Options::default();
    options.create_if_missing(true);
    let history: HistoryOptions =
        serde_json::from_str(&std::env::var("MAKO_EMBEDDED_HISTORY").unwrap()).unwrap();
    if let Some(window) = history.window {
        options.set_history_window(window);
    }
    if let Some(age) = history.max_snapshot_age_seconds {
        options.set_max_snapshot_age_seconds(age);
    }
    options
        .set_replication(ReplicationOptions {
            group_id: 87001,
            replica_id: id,
            initial_voters: vec![1, 2, 3],
            peers: (0..4)
                .map(|i| ReplicaPeer {
                    id: i as u16 + 1,
                    raft_address: format!("127.0.0.1:{}", ports[i * 2]),
                    transaction_address: format!("127.0.0.1:{}", ports[i * 2 + 1]),
                })
                .collect(),
        })
        .unwrap();
    let db = DB::open(&options, &path).unwrap();
    println!("REPLY {}", json!({"opened": true}));
    std::io::stdout().flush().unwrap();
    for line in std::io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let command = request["command"].as_str().unwrap();
        if command == "stop" {
            break;
        }
        let reply = match command {
            "status" => status_reply(db.replica_status()),
            "authority" => status_reply(db.check_authority(Duration::from_millis(500))),
            "history" => serde_json::to_value(db.history_status().unwrap()).unwrap(),
            "set_history" => {
                let options = serde_json::from_value(request["value"].clone()).unwrap();
                match db.set_history(options) {
                    Ok(status) => serde_json::to_value(status).unwrap(),
                    Err(e) => json!({"error":format!("{:?}", e.kind())}),
                }
            }
            "window" => {
                let window = serde_json::from_value(request["value"].clone()).unwrap();
                json!({"ok": db.set_history_window(window).is_ok()})
            }
            "capture" => match db.snapshot().timestamp() {
                Ok(at) => json!({"ok":true, "at":at}),
                Err(e) => read_error("capture", e),
            },
            "at" => {
                let at = serde_json::from_value(request["at"].clone()).unwrap();
                point_reply(
                    db.snapshot_at(at)
                        .and_then(|snapshot| snapshot.get(b"left")),
                )
            }
            "admission" => {
                let term = db.check_authority(Duration::from_secs(2)).unwrap().term;
                let view = |expected| {
                    db.with_transaction_admission(std::sync::Arc::new(move |captured| {
                        if captured == Some(expected) {
                            Ok(())
                        } else {
                            Err(mako_rocksdb::Error::new(
                                mako_rocksdb::ErrorKind::TryAgain,
                                "term mismatch",
                            ))
                        }
                    }))
                };
                let admitted = view(term);
                let written = admitted.put(b"admission", b"captured");
                let read = point_reply(admitted.snapshot().get(b"admission"));
                let refused = view(term + 1);
                let wrong_write = refused.put(b"admission", b"wrong");
                let wrong_read = point_reply(refused.snapshot().get(b"admission"));
                json!({"ok": written.is_ok() && wrong_write.is_err(),
                    "write":format!("{written:?}"), "wrong_write":format!("{wrong_write:?}"),
                    "snapshot":read, "refused":wrong_read, "current":point_reply(db.get(b"admission"))})
            }
            "write" => {
                let tx = db.transaction();
                let prepared = tx
                    .put(b"left", request["value"].as_str().unwrap().as_bytes())
                    .and_then(|()| tx.put(b"right", request["value"].as_str().unwrap().as_bytes()));
                let id = tx.transaction_id();
                let result = prepared.and_then(|()| tx.commit());
                json!({"ok": result.is_ok(), "id": id,
                    "status": status_reply(db.replica_status()),
                    "error": result.err().map(|e| format!("{:?}", e.kind()))})
            }
            "read" => {
                let read = || {
                    let tx = db.transaction();
                    let left = tx.get(b"left").map_err(|e| read_error("left", e))?;
                    let right = tx.get(b"right").map_err(|e| read_error("right", e))?;
                    tx.commit().map_err(|e| read_error("commit", e))?;
                    Ok(json!({"ok":true,"left":left,"right":right}))
                };
                read().unwrap_or_else(|error| error)
            }
            "resolve" => match db.resolve(serde_json::from_value(request["id"].clone()).unwrap()) {
                Ok(outcome) => json!({"ok":true,"outcome":format!("{outcome:?}")}),
                Err(e) => json!({"ok":false,"error":e.to_string()}),
            },
            "member" => {
                let id = request["id"].as_u64().unwrap() as u16;
                let change = match request["action"].as_str().unwrap() {
                    "add" => MembershipChange::AddLearner(id),
                    "promote" => MembershipChange::Promote(id),
                    "remove" => MembershipChange::Remove(id),
                    _ => panic!("unknown membership action"),
                };
                let result = db.change_membership(
                    request["term"].as_u64().unwrap(),
                    request["index"].as_u64().unwrap(),
                    change,
                    Duration::from_secs(2),
                );
                json!({"ok":result.is_ok(),"error":result.err().map(|e|e.to_string())})
            }
            _ => panic!("unknown command"),
        };
        println!("REPLY {reply}");
        std::io::stdout().flush().unwrap();
    }
}

struct Application {
    log_path: PathBuf,
    child: Child,
    input: ChildStdin,
    output: Receiver<String>,
    reader: Option<thread::JoinHandle<()>>,
}
impl Application {
    fn start(root: &Path, id: usize, ports: &[u16]) -> Self {
        Self::with_history(root, id, ports, HistoryOptions::default())
    }
    fn with_history(root: &Path, id: usize, ports: &[u16], history: HistoryOptions) -> Self {
        let log_path = root.join(format!("replica-{id}.stderr"));
        let log = std::fs::File::create(&log_path).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "linked_replica_child", "--nocapture"])
            .env("MAKO_EMBEDDED_PATH", root.join(format!("db-{id}")))
            .env("MAKO_EMBEDDED_ID", id.to_string())
            .env(
                "MAKO_EMBEDDED_HISTORY",
                serde_json::to_string(&history).unwrap(),
            )
            .env("MAKO_EMBEDDED_PORTS", serde_json::to_string(ports).unwrap())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(log)
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (send, output) = mpsc::channel();
        let reader = thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else {
                    break;
                };
                if let Some(reply) = line.strip_prefix("REPLY ") {
                    if send.send(reply.to_owned()).is_err() {
                        break;
                    }
                }
            }
        });
        let mut app = Self {
            log_path,
            child,
            input,
            output,
            reader: Some(reader),
        };
        assert_eq!(
            app.receive(TIMEOUT)["opened"],
            true,
            "logs: {}",
            root.display()
        );
        app
    }
    fn history(&mut self) -> HistoryStatus {
        serde_json::from_value(self.request(json!({"command":"history"}))).unwrap()
    }
    fn set_history(&mut self, value: Value) -> Value {
        self.request(json!({"command":"set_history","value":value}))
    }
    fn receive(&mut self, timeout: Duration) -> Value {
        let line = self.output.recv_timeout(timeout).unwrap_or_else(|e| {
            panic!(
                "application {}: {e}; exit {:?}; stderr {}",
                self.child.id(),
                self.child.try_wait(),
                std::fs::read_to_string(&self.log_path).unwrap_or_default()
            )
        });
        serde_json::from_str(&line).unwrap()
    }
    fn request(&mut self, request: Value) -> Value {
        self.request_until(request, Instant::now() + TIMEOUT)
    }
    fn request_until(&mut self, request: Value, end: Instant) -> Value {
        writeln!(self.input, "{request}").unwrap();
        self.input.flush().unwrap();
        self.receive(end.saturating_duration_since(Instant::now()))
    }
}
impl Drop for Application {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

// Killing a leader can leave its followers without contact for an entire
// election. Check the expiry boundary as well as health on recovery.
fn check_contact(i: usize, status: &Value) -> bool {
    assert_eq!(status["ok"], true, "{status}");
    assert_eq!(status["node"], i + 1, "{status}");
    assert_eq!(status["awaiting_snapshot"], false, "{status}");
    let reason = status["stalled"].as_str().unwrap_or_default();
    let expired = match status["age_ms"].as_u64() {
        Some(ms) => ms >= 9_000,
        None => reason.contains("(none since startup)"),
    };
    if !expired {
        assert_eq!(status["healthy"], true, "{status}");
        return true;
    }
    assert_eq!(status["healthy"], false, "{status}");
    assert_eq!(status["serving"], false, "{status}");
    let expected = if status["leader"] == status["node"] {
        "no contact with a voting majority for three election timeouts"
    } else {
        "no contact with a leader for three election timeouts"
    };
    assert!(reason.starts_with(expected), "{status}");
    false
}

fn leader(apps: &mut [Option<Application>]) -> usize {
    leader_until(apps, Instant::now() + TIMEOUT)
}

fn leader_until(apps: &mut [Option<Application>], end: Instant) -> usize {
    loop {
        assert!(Instant::now() < end, "leader election deadline");
        let mut all_healthy = true;
        let mut candidates = Vec::new();
        for (i, app) in apps.iter_mut().enumerate() {
            if let Some(app) = app {
                let status = app.request_until(json!({"command":"status"}), end);
                all_healthy &= check_contact(i, &status);
                if status["serving"] == true {
                    candidates.push(i);
                }
            }
        }
        // Require every surviving application to recover before accepting
        // the fresh authority check, even those after the leader in the list.
        if all_healthy {
            for i in candidates {
                let app = apps[i].as_mut().unwrap();
                if app.request_until(json!({"command":"authority"}), end)["ok"] == true {
                    return i;
                }
            }
        }
        assert!(Instant::now() < end, "leader election deadline");
        thread::sleep(Duration::from_millis(40));
    }
}

// Log the reply before querying peers so a stopped peer cannot hide it.
fn read_reply(apps: &mut [Option<Application>], i: usize, request: Value, end: Instant) -> Value {
    let reply = apps[i]
        .as_mut()
        .unwrap()
        .request_until(request.clone(), end);
    eprintln!("replica {} {request} reply={reply}", i + 1);
    for (j, app) in apps.iter_mut().enumerate() {
        let status = match app {
            Some(app) => app.request_until(json!({"command":"status"}), end),
            None => json!({"offline":true}),
        };
        eprintln!("replica {} status={status}", j + 1);
    }
    reply
}

fn read_after_election(apps: &mut [Option<Application>], write: &Value, expected: &[u8]) -> usize {
    let end = Instant::now() + TIMEOUT;
    eprintln!("before failover write={write}");
    loop {
        let i = leader_until(apps, end);
        let reply = read_reply(apps, i, json!({"command":"read"}), end);
        // A fresh transaction is safe after UnknownCommit because this one only reads.
        if reply["ok"] == false
            && matches!(
                reply["kind"].as_str(),
                Some("TryAgain" | "Busy" | "UnknownCommit")
            )
        {
            assert!(Instant::now() < end, "read deadline: {reply}");
            thread::sleep(Duration::from_millis(40));
            continue;
        }
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["left"], json!(expected), "{reply}");
        assert_eq!(reply["right"], reply["left"], "{reply}");
        return i;
    }
}

fn capture(apps: &mut [Option<Application>], i: usize) -> MakoTimestamp {
    let reply = read_reply(
        apps,
        i,
        json!({"command":"capture"}),
        Instant::now() + TIMEOUT,
    );
    assert_eq!(reply["ok"], true, "{reply}");
    serde_json::from_value(reply["at"].clone()).unwrap()
}

fn check_at(
    apps: &mut [Option<Application>],
    i: usize,
    at: MakoTimestamp,
    expected: Result<&[u8], ErrorKind>,
) {
    let reply = read_reply(
        apps,
        i,
        json!({"command":"at","at":at}),
        Instant::now() + TIMEOUT,
    );
    assert_eq!(reply["ok"], expected.is_ok(), "{reply}");
    match expected {
        Ok(value) => assert_eq!(reply["value"], json!(value), "{reply}"),
        Err(kind) => assert_eq!(reply["kind"], format!("{kind:?}"), "{reply}"),
    }
}

fn member(app: &mut Application, action: &str, id: u16) {
    let end = Instant::now() + TIMEOUT;
    loop {
        let status = app.request(json!({"command":"status"}));
        let field = match action {
            "add" => "learners",
            "promote" => "voters",
            _ => "removed",
        };
        if status[field].as_array().unwrap().contains(&json!(id)) {
            return;
        }
        let reply = app.request(json!({"command":"member", "action":action, "id":id,
            "term":status["term"], "index":status["membership"]}));
        assert!(Instant::now() < end, "membership deadline: {reply}");
        thread::sleep(Duration::from_millis(40));
    }
}

fn replica_addresses() -> (PathBuf, Vec<u16>) {
    let root: PathBuf = std::env::temp_dir().join(format!(
        "mako-embedded-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    let ports: Vec<_> = (0..8)
        .map(|_| mako_test_ports::socket_addr().port())
        .collect();
    assert_eq!(ports.len(), 8);
    (root, ports)
}

#[test]
fn embedded_applications_survive_election_quorum_loss_and_membership_changes() {
    let (root, ports) = replica_addresses();
    let mut apps: Vec<Option<Application>> = vec![None, None, None, None];
    apps[0] = Some(Application::start(&root, 1, &ports));
    let initial = apps[0]
        .as_mut()
        .unwrap()
        .request(json!({"command":"status"}));
    assert_eq!(initial["healthy"], true);
    assert_eq!(
        initial["serving"], false,
        "a follower must open without a quorum"
    );
    for (i, slot) in apps.iter_mut().enumerate().take(3).skip(1) {
        *slot = Some(Application::start(&root, i + 1, &ports));
    }
    let first = leader(&mut apps);
    let admission = read_reply(
        &mut apps,
        first,
        json!({"command":"admission"}),
        Instant::now() + TIMEOUT,
    );
    assert_eq!(admission["ok"], true, "{admission}");
    for read in ["snapshot", "current"] {
        assert_eq!(admission[read]["ok"], true, "{admission}");
        assert_eq!(admission[read]["value"], json!(b"captured"), "{admission}");
    }
    assert_eq!(admission["refused"]["ok"], false, "{admission}");
    let write = apps[first]
        .as_mut()
        .unwrap()
        .request(json!({"command":"write","value":"acknowledged"}));
    assert_eq!(write["ok"], true, "{write}");
    drop(apps[first].take());
    let next = read_after_election(&mut apps, &write, b"acknowledged");
    assert_ne!(first, next);
    let resolved = apps[next]
        .as_mut()
        .unwrap()
        .request(json!({"command":"resolve","id":write["id"]}));
    assert_eq!(resolved["ok"], true, "{resolved}");
    assert_eq!(resolved["outcome"], "Commit", "{resolved}");
    let other = (0..3).find(|&i| i != first && i != next).unwrap();
    drop(apps[other].take());
    assert_eq!(
        apps[next]
            .as_mut()
            .unwrap()
            .request(json!({"command":"authority"}))["ok"],
        false
    );
    let isolated = apps[next]
        .as_mut()
        .unwrap()
        .request(json!({"command":"write","value":"isolated"}));
    assert_eq!(
        isolated["ok"], false,
        "isolated leader acknowledged a write"
    );
    // Observe the whole loss of quorum, including the period before
    // the old leader's last confirmed round becomes too old for health.
    let end = Instant::now() + TIMEOUT;
    loop {
        let status = apps[next]
            .as_mut()
            .unwrap()
            .request(json!({"command":"status"}));
        if !check_contact(next, &status) {
            assert_eq!(status["leader"], next + 1, "{status}");
            assert!(status["age_ms"].as_u64().is_some(), "{status}");
            break;
        }
        assert!(Instant::now() < end, "contact expiry deadline: {status}");
        thread::sleep(Duration::from_millis(40));
    }
    apps[first] = Some(Application::start(&root, first + 1, &ports));
    apps[other] = Some(Application::start(&root, other + 1, &ports));
    let current = leader(&mut apps);
    if isolated["error"] == "UnknownCommit" {
        assert!(!isolated["id"].is_null());
        let result = apps[current]
            .as_mut()
            .unwrap()
            .request(json!({"command":"resolve","id":isolated["id"]}));
        assert_eq!(result["ok"], true, "{result}");
    }
    apps[3] = Some(Application::start(&root, 4, &ports));
    member(apps[current].as_mut().unwrap(), "add", 4);
    member(apps[current].as_mut().unwrap(), "promote", 4);
    let removed = (0..3).find(|&i| i != current).unwrap();
    member(
        apps[current].as_mut().unwrap(),
        "remove",
        removed as u16 + 1,
    );
    let final_write = apps[current]
        .as_mut()
        .unwrap()
        .request(json!({"command":"write","value":"replacement"}));
    assert_eq!(final_write["ok"], true, "{final_write}");
    drop(apps[current].take());
    drop(apps[removed].take());
    read_after_election(&mut apps, &final_write, b"replacement");
    drop(apps);
    std::fs::remove_dir_all(&root).unwrap();
}

/// Go through SRPC as well as the public in-process handle. A follower
/// without a valid stream must still distinguish expiry from a redirect.
fn expired_requests(
    ports: &[u16],
    leader: usize,
    at: mako_rocksdb::MakoTimestamp,
    cut: mako_rocksdb::MakoTimestamp,
) {
    use mako_runtime::{
        rpc::Network,
        wire::{self, Action, Message, Reply},
    };
    use mako_sharding::{
        full_scan_core as scan,
        types::{Grant, TxnId, NO_SNAPSHOT},
    };
    let network = Network::default();
    let stream = wire::Stream { node: 0, worker: 3 };
    let call = |idx: usize, msg| {
        network
            .call(&format!("127.0.0.1:{}", ports[2 * idx + 1]), msg, TIMEOUT)
            .unwrap()
    };
    let Reply::OpenStream(Ok(incarnation)) =
        call(leader, Message::OpenStream { stream, nonce: 717 })
    else {
        panic!("leader failed to open the participant stream");
    };
    let access = wire::Access {
        table: wire::TableKey {
            table: 1,
            warehouse: 0,
        },
        route: None,
    };
    let get = |timestamp| Action::SnapshotGet {
        access: access.clone(),
        key: b"left".to_vec(),
        timestamp,
    };
    let message = |attempt, sequence, action| {
        Message::Participant(wire::Request {
            stream,
            identity: wire::Identity {
                incarnation,
                attempt,
                sequence,
                // Match the public facade's stream term (independent of Raft).
                term: 0,
            },
            action,
        })
    };
    for attempt in 1..=3 {
        let action = if attempt == 1 {
            get(at)
        } else {
            let page = scan::BoundRequest {
                identity: scan::ScanIdentity {
                    transaction: TxnId {
                        client: incarnation,
                        sequence: attempt,
                    },
                    grant: Grant {
                        owner: 0,
                        ownership_version: 0,
                    },
                    snapshot_version: NO_SNAPSHOT,
                    table: 1,
                    fixed_coordinate: false,
                    coordinate: vec![],
                },
                bounds: scan::Request {
                    lo: vec![],
                    hi: None,
                    cursor: None,
                    reverse: attempt == 3,
                },
            };
            let mut request = vec![0; 84];
            let len = page.encode(&mut request).unwrap();
            request.truncate(len);
            Action::SnapshotScanPage {
                access: access.clone(),
                request,
                timestamp: at,
            }
        };
        let expired = message(attempt, 1, action);
        for idx in 0..3 {
            let response = call(idx, expired.clone());
            let err = match response {
                Reply::Error(e) if idx != leader => e,
                Reply::Participant(r) if idx == leader => r.result.unwrap_err(),
                other => panic!("unexpected history response {other:?}"),
            };
            assert_eq!(err.code, wire::ErrorCode::SnapshotTooOld, "{err:?}");
        }
    }
    // The expired reads terminated their attempts without poisoning the lane.
    let response = call(leader, message(4, 1, get(cut)));
    assert!(
        matches!(&response, Reply::Participant(r)
        if matches!(&r.result, Ok(wire::Value::Point { value: Some(v), .. }) if v == b"new")),
        "{response:?}"
    );
    assert!(matches!(call(leader, message(4, 2, Action::Abort)),
        Reply::Participant(r) if r.result == Ok(wire::Value::Done)));
}

fn catch_up(apps: &mut [Option<Application>], after: MakoTimestamp) -> MakoTimestamp {
    let end = Instant::now() + TIMEOUT;
    loop {
        let observed: Vec<_> = apps
            .iter_mut()
            .flatten()
            .map(|app| {
                let status = app.request(json!({"command":"history"}));
                let cutoff: MakoTimestamp =
                    serde_json::from_value(status["cutoff"].clone()).unwrap();
                (status["window"].clone(), cutoff)
            })
            .collect();
        let latest = observed[0].1;
        if latest > after
            && observed
                .iter()
                .all(|(window, c)| *window == 0 && *c == latest)
        {
            return latest;
        }
        assert!(
            Instant::now() < end,
            "window and cutoff did not converge: {observed:?}"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn replicated_history_survives_election_and_restart() {
    let (root, ports) = replica_addresses();
    let mut apps: Vec<_> = (1..=3)
        .map(|id| Some(Application::start(&root, id, &ports)))
        .collect();
    let first = leader(&mut apps);
    let other = apps[(first + 1) % 3].as_mut().unwrap();
    assert_eq!(
        other.request(json!({"command":"window","value":0}))["ok"],
        false
    );
    let primary = apps[first].as_mut().unwrap();
    assert_eq!(
        primary.request(json!({"command":"window","value":"keep_all"}))["ok"],
        true
    );
    assert_eq!(
        primary.request(json!({"command":"write","value":"old"}))["ok"],
        true
    );
    let at = capture(&mut apps, first);
    let primary = apps[first].as_mut().unwrap();
    assert_eq!(
        primary.request(json!({"command":"write","value":"new"}))["ok"],
        true
    );
    check_at(&mut apps, first, at, Ok(b"old"));
    let primary = apps[first].as_mut().unwrap();
    assert_eq!(
        primary.request(json!({"command":"window","value":0}))["ok"],
        true
    );

    let cut = catch_up(&mut apps, at);
    expired_requests(&ports, first, at, cut);
    for i in 0..apps.len() {
        check_at(&mut apps, i, at, Err(ErrorKind::SnapshotTooOld));
    }
    check_at(&mut apps, first, cut, Ok(b"new"));
    drop(apps[first].take());
    let next = leader(&mut apps);
    let primary = apps[next].as_mut().unwrap();
    assert_eq!(
        primary.request(json!({"command":"write","value":"after"}))["ok"],
        true
    );
    let advanced = catch_up(&mut apps, cut);
    apps[first] = Some(Application::start(&root, first + 1, &ports));
    assert!(catch_up(&mut apps, cut) >= advanced);
    check_at(&mut apps, first, cut, Err(ErrorKind::SnapshotTooOld));
    drop(apps);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn live_history_follows_leadership_and_preserves_unspecified_local_defaults() {
    let (root, ports) = replica_addresses();
    let max_window = u64::MAX / 1_000_000;
    let defaults = |i: usize| HistoryOptions {
        window: Some(HistoryWindow::Seconds(max_window - i as u64)),
        max_snapshot_age_seconds: Some(100 + i as u64),
    };
    let start = |i| Some(Application::with_history(&root, i + 1, &ports, defaults(i)));
    let mut apps: Vec<_> = (0..3).map(start).collect();
    let first = leader(&mut apps);
    let primary = apps[first].as_mut().unwrap();
    let initial = primary.history();
    assert_eq!(Some(initial.window), defaults(first).window);
    let age = initial.max_snapshot_age_seconds;
    assert_eq!(Some(age), defaults(first).max_snapshot_age_seconds);
    // Explicit even when equal to this leader's default. Do not also
    // replicate the untouched window when logging a partial change.
    assert_eq!(
        primary.set_history(json!({"max_snapshot_age_seconds":age}))["max_snapshot_age_seconds"],
        age
    );
    assert_eq!(
        primary.request(json!({"command":"write","value":"old"}))["ok"],
        true
    );
    let at = capture(&mut apps, first);
    drop(apps[first].take());
    let second = leader(&mut apps);
    let primary = apps[second].as_mut().unwrap();
    let after = primary.history();
    assert_eq!(after.cutoff, MakoTimestamp::ZERO);
    assert_eq!(Some(after.window), defaults(second).window);
    assert_ne!(after.window, initial.window);
    assert_eq!(after.max_snapshot_age_seconds, age);
    for invalid in [
        json!({}),
        json!({"window":max_window + 1, "max_snapshot_age_seconds":1}),
        json!({"window":0, "max_snapshot_age_seconds":0}),
    ] {
        assert_eq!(primary.set_history(invalid)["error"], "InvalidArgument");
        assert_eq!(primary.history(), after);
    }
    let full =
        primary.set_history(json!({"window":max_window, "max_snapshot_age_seconds":u64::MAX}));
    assert_eq!(full["window"], max_window);
    assert_eq!(full["max_snapshot_age_seconds"], u64::MAX);
    assert_eq!(
        primary.request(json!({"command":"write","value":"new"}))["ok"],
        true
    );
    thread::sleep(Duration::from_millis(1200));
    assert_eq!(primary.history().cutoff, MakoTimestamp::ZERO);
    assert_eq!(
        primary.set_history(json!({"window":"keep_all"}))["window"],
        "keep_all"
    );
    apps[first] = start(first);
    // Catch the restarted voter up before removing the second leader.
    let end = Instant::now() + TIMEOUT;
    while apps[first].as_mut().unwrap().history().window != HistoryWindow::KeepAll {
        assert!(
            Instant::now() < end,
            "restarted voter did not apply settings"
        );
        thread::sleep(Duration::from_millis(50));
    }
    drop(apps[second].take());
    let third = leader(&mut apps);
    let primary = apps[third].as_mut().unwrap();
    let status = primary.history();
    assert_eq!(status.window, HistoryWindow::KeepAll);
    assert_eq!(status.max_snapshot_age_seconds, u64::MAX);
    assert_eq!(status.cutoff, MakoTimestamp::ZERO);
    check_at(&mut apps, third, at, Ok(b"old"));
    let primary = apps[third].as_mut().unwrap();
    assert_eq!(primary.set_history(json!({"window":0}))["window"], 0);
    let cut = catch_up(&mut apps, at);
    for i in 0..apps.len() {
        if let Some(app) = &mut apps[i] {
            assert_eq!(app.history().max_snapshot_age_seconds, u64::MAX);
            check_at(&mut apps, i, at, Err(ErrorKind::SnapshotTooOld));
        }
    }
    let primary = apps[third].as_mut().unwrap();
    assert_eq!(
        primary.set_history(json!({"window":"keep_all"}))["window"],
        "keep_all"
    );
    assert_eq!(primary.history().cutoff, cut);
    check_at(&mut apps, third, at, Err(ErrorKind::SnapshotTooOld));
    drop(apps);
    std::fs::remove_dir_all(root).unwrap();
}
