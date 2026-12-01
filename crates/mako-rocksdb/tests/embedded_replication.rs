//! Every child is an application linking the public DB API, not mako_node.
use mako_rocksdb::{MembershipChange, Options, ReplicaPeer, ReplicationOptions, DB};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(60);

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
            "status" | "authority" => {
                let result = if command == "status" {
                    db.replica_status()
                } else {
                    db.check_authority(Duration::from_millis(500))
                };
                match result {
                    Ok(s) => json!({"ok": true, "healthy": s.healthy, "serving": s.serving,
                        "leader": s.leader_id, "term": s.term, "commit": s.committed_index,
                        "applied": s.applied_index, "membership": s.membership_index,
                        "voters": s.voters, "learners": s.learners, "removed": s.removed}),
                    Err(e) => json!({"ok": false, "error": e.to_string()}),
                }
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
                let read = admitted.snapshot().get(b"admission");
                let refused = view(term + 1);
                let wrong_write = refused.put(b"admission", b"wrong");
                let wrong_read = refused.snapshot().get(b"admission");
                json!({"ok": written.is_ok() && read.ok().flatten() == Some(b"captured".to_vec())
                    && wrong_write.is_err() && wrong_read.is_err()
                    && db.get(b"admission").ok().flatten() == Some(b"captured".to_vec())})
            }
            "write" => {
                let tx = db.transaction();
                let prepared = tx
                    .put(b"left", request["value"].as_str().unwrap().as_bytes())
                    .and_then(|()| tx.put(b"right", request["value"].as_str().unwrap().as_bytes()));
                let id = tx.transaction_id();
                let result = prepared.and_then(|()| tx.commit());
                json!({"ok": result.is_ok(), "id": id,
                    "error": result.err().map(|e| format!("{:?}", e.kind()))})
            }
            "read" => {
                let tx = db.transaction();
                let result = tx
                    .get(b"left")
                    .and_then(|left| tx.get(b"right").map(|right| (left, right)))
                    .and_then(|values| tx.commit().map(|()| values));
                match result {
                    Ok((left, right)) => json!({"ok":true,"left":left,"right":right}),
                    Err(e) => json!({"ok":false,"error":e.to_string()}),
                }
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
        let log_path = root.join(format!("replica-{id}.stderr"));
        let log = std::fs::File::create(&log_path).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "linked_replica_child", "--nocapture"])
            .env("MAKO_EMBEDDED_PATH", root.join(format!("db-{id}")))
            .env("MAKO_EMBEDDED_ID", id.to_string())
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
        assert_eq!(app.receive()["opened"], true, "logs: {}", root.display());
        app
    }
    fn receive(&mut self) -> Value {
        let line = self.output.recv_timeout(TIMEOUT).unwrap_or_else(|e| {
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
        writeln!(self.input, "{request}").unwrap();
        self.input.flush().unwrap();
        self.receive()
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

fn leader(apps: &mut [Option<Application>]) -> usize {
    let end = Instant::now() + TIMEOUT;
    loop {
        for (i, app) in apps.iter_mut().enumerate() {
            if let Some(app) = app {
                let status = app.request(json!({"command":"status"}));
                assert_eq!(status["healthy"], true, "{status}");
                if status["serving"] == true
                    && app.request(json!({"command":"authority"}))["ok"] == true
                {
                    return i;
                }
            }
        }
        assert!(Instant::now() < end, "leader election deadline");
        thread::sleep(Duration::from_millis(40));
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

#[test]
fn embedded_applications_survive_election_quorum_loss_and_membership_changes() {
    let root: PathBuf = std::env::temp_dir().join(format!(
        "mako-embedded-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    // This band is reserved from automatic ephemeral allocation by the runner.
    let sockets: Vec<_> = (41000..64000)
        .filter_map(|port| TcpListener::bind(("127.0.0.1", port)).ok())
        .take(8)
        .collect();
    assert_eq!(sockets.len(), 8);
    let ports: Vec<_> = sockets
        .iter()
        .map(|s| s.local_addr().unwrap().port())
        .collect();
    drop(sockets);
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
    assert_eq!(
        apps[first]
            .as_mut()
            .unwrap()
            .request(json!({"command":"admission"}))["ok"],
        true
    );
    let write = apps[first]
        .as_mut()
        .unwrap()
        .request(json!({"command":"write","value":"acknowledged"}));
    assert_eq!(write["ok"], true, "{write}");
    drop(apps[first].take());
    let next = leader(&mut apps);
    assert_ne!(first, next);
    let recovered = apps[next]
        .as_mut()
        .unwrap()
        .request(json!({"command":"read"}));
    assert_eq!(recovered["left"], json!(b"acknowledged".to_vec()));
    assert_eq!(recovered["right"], recovered["left"]);
    let resolved = apps[next]
        .as_mut()
        .unwrap()
        .request(json!({"command":"resolve","id":write["id"]}));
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
    let replacement = leader(&mut apps);
    let read = apps[replacement]
        .as_mut()
        .unwrap()
        .request(json!({"command":"read"}));
    assert_eq!(read["left"], json!(b"replacement".to_vec()));
    assert_eq!(read["right"], read["left"]);
    drop(apps);
    std::fs::remove_dir_all(&root).unwrap();
}
