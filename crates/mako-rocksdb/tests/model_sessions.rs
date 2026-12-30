//! Mako book, "Numbered transactions", "Gateway and application APIs" and
//! "Isolation and uncertain results". Only the pipelined wire API lets callers
//! choose gaps and acknowledge a prefix independently of the request number.
#![cfg(feature = "rocksdb-engine")]

mod model;

use mako_rocksdb::{ErrorKind, IteratorMode, Outcome, SessionLimits, TransactionId, DB};
use mako_runtime::{
    rpc::Network,
    wire::{
        ErrorCode, GatewayRequest, GatewayResponse, GatewaySession, Message, Reply, RouteRequest,
        Target,
    },
};
use mako_sharding::gateway::{COMMITTED, DELETE, INSERT, PUT};
use model::Rows;
use serde_json::json;
use std::{collections::BTreeMap, path::Path, thread, time::Duration};

const WAIT: Duration = Duration::from_secs(3);

fn open(root: &Path, address: &str, create: bool) -> DB {
    let config = serde_json::from_value(json!({
        "engine": {"kind": "rocksdb", "directory": root.join("data")},
        "persistence": {"directory": root.join("journal"), "create": create, "sync_writes": true},
        "owner": 0, "nodes": 1, "listen": address, "workers": 6, "gateway_workers": 4,
        "tables": [{"id": 1, "name": "default", "kind": "static", "warehouse": false, "initial_owner": 0}]
    })).unwrap();
    let db = DB::open_config(config).unwrap();
    db.wait_ready(WAIT).unwrap();
    db
}

fn check(db: &DB, rows: &Rows) {
    let actual = model::scan(db.snapshot().iterator(IteratorMode::Start));
    assert_eq!(&actual, rows, "session effects");
}

// Keep number 1 open while 2 and 3 commit and 4 aborts. The gap prevents
// later calls from implicitly retiring 2, 3 or 4.
fn concurrent(db: &DB, rows: &mut Rows) -> TransactionId {
    let mut transactions = vec![];
    let mut ids = vec![];
    for n in 1..=4u8 {
        let tx = db.transaction();
        tx.put([n], [n]).unwrap();
        let id = tx.transaction_id().unwrap();
        assert_eq!(id.attempt, n as u64);
        ids.push(id);
        assert_eq!(id.session(), ids[0].session());
        transactions.push(tx);
    }
    transactions.pop().unwrap().rollback().unwrap();
    thread::scope(|scope| {
        for _ in 0..2 {
            let tx = transactions.pop().unwrap();
            scope.spawn(move || tx.commit().unwrap());
        }
    });
    rows.insert(vec![2], vec![2]);
    rows.insert(vec![3], vec![3]);
    for _ in 0..2 {
        assert_eq!(db.resolve(ids[1]).unwrap(), Outcome::Commit);
        assert_eq!(db.resolve(ids[2]).unwrap(), Outcome::Commit);
        assert_eq!(db.resolve(ids[3]).unwrap(), Outcome::Abort);
    }
    assert_eq!(
        db.put(b"past-window", b"x").unwrap_err().kind(),
        ErrorKind::SessionBusy
    );
    // The snapshot used by check is itself another read attempt. Leave
    // room for that request while 1 still holds the prefix at zero.
    db.set_session_limits(SessionLimits {
        window: 8,
        ..SessionLimits::default()
    })
    .unwrap();
    check(db, rows);
    transactions.pop().unwrap().commit().unwrap();
    rows.insert(vec![1], vec![1]);
    check(db, rows);
    ids[2]
}

struct Gateway {
    net: Network,
    address: String,
    session: GatewaySession,
    target: Target,
}

impl Gateway {
    fn new(address: String) -> Self {
        let net = Network::default();
        let session = match net
            .call(&address, Message::OpenSession(None), WAIT)
            .unwrap()
        {
            Reply::Session(Ok(Some(session))) => session,
            r => panic!("open session: {r:?}"),
        };
        let route = RouteRequest {
            table: None,
            name: Some("default".into()),
            warehouse: 0,
            key: vec![9],
        };
        let target = match net.call(&address, Message::Route(route), WAIT).unwrap() {
            Reply::Route(Ok(target)) => target,
            r => panic!("route: {r:?}"),
        };
        Self {
            net,
            address,
            session,
            target,
        }
    }

    fn request(&self, sequence: u64, kind: u32, key: u8, value: Vec<u8>) -> GatewayRequest {
        GatewayRequest {
            client: self.session.client.id,
            sequence,
            kind,
            session: self.session.group,
            target: Some(self.target.clone()),
            key: vec![key],
            value,
            forwarded: false,
        }
    }

    fn send(&self, req: &GatewayRequest, acknowledged: u64) -> Result<GatewayResponse, ErrorCode> {
        let message = Message::NumberedGateway {
            request: req.clone(),
            token: self.session.client.token,
            acknowledged,
        };
        match self.net.call(&self.address, message, WAIT).unwrap() {
            Reply::Gateway(response) => Ok(response),
            Reply::Error(e) => Err(e.code),
            r => panic!("number {}: {r:?}", req.sequence),
        }
    }
}

#[derive(Default)]
struct Model {
    rows: Rows,
    replies: BTreeMap<u64, GatewayResponse>,
    ack: u64,
}

impl Model {
    fn receive(&mut self, req: &GatewayRequest, ack: u64, answer: GatewayResponse) {
        self.ack = self.ack.max(ack);
        self.replies.retain(|n, _| *n > self.ack);
        assert!(req.sequence > self.ack);
        if let Some(saved) = self.replies.get(&req.sequence) {
            assert_eq!(&answer, saved, "retry of {}", req.sequence);
            return;
        }
        assert_eq!((answer.client, answer.sequence), (req.client, req.sequence));
        assert_eq!(answer.outcome, COMMITTED, "{req:?} -> {answer:?}");
        assert_eq!(answer.status, 0, "{answer:?}");
        match req.kind {
            DELETE => assert_eq!(answer.op_result, self.rows.remove(&req.key).is_some()),
            INSERT if self.rows.contains_key(&req.key) => assert!(!answer.op_result),
            PUT | INSERT => {
                if req.kind == INSERT {
                    assert!(answer.op_result);
                }
                self.rows.insert(req.key.clone(), req.value.clone());
            }
            _ => unreachable!(),
        }
        self.replies.insert(req.sequence, answer);
    }

    fn deliver(&mut self, db: &DB, gateway: &Gateway, req: &GatewayRequest, ack: u64) {
        let result = gateway.send(req, ack);
        if req.sequence <= self.ack.max(ack) {
            assert_eq!(
                result,
                Err(ErrorCode::OldNumber),
                "retired {}",
                req.sequence
            );
        } else {
            self.receive(req, ack, result.unwrap());
        }
        check(db, &self.rows);
    }
}

#[test]
fn numbers_survive_reconnect() {
    model::run("sessions", |root, rng, scale| {
        let address = mako_test_ports::address();
        let mut db = open(root, &address, true);
        let limits = SessionLimits {
            window: 4,
            ..SessionLimits::default()
        };
        db.set_session_limits(limits).unwrap();
        let mut model = Model::default();
        let local = concurrent(&db, &mut model.rows);
        db.set_session_limits(limits).unwrap();
        let mut gateway = Gateway::new(address.clone());
        let mut last = None;
        for round in 0..scale {
            let base = 8 * round as u64;
            let a = 10 + rng.pick(4) as u8 * 2;
            let b = a + 1;
            let mut value = || rng.next().to_be_bytes().to_vec();
            let one = gateway.request(base + 1, PUT, a, value());
            let two = gateway.request(base + 2, INSERT, a, value());
            let three = gateway.request(base + 3, DELETE, b, vec![]);
            let four = gateway.request(base + 4, PUT, b, value());
            let five = gateway.request(base + 5, PUT, a, value());
            let six = gateway.request(base + 6, INSERT, b, value());
            let seven = gateway.request(base + 7, INSERT, a, value());
            let eight = gateway.request(base + 8, DELETE, a, vec![]);

            // Independent keys commute. Race a duplicate delivery of 2 with
            // its first delivery, then retry it after 1 changed the same row.
            thread::scope(|s| {
                let first = s.spawn(|| gateway.send(&two, base));
                let second = s.spawn(|| gateway.send(&two, base));
                let fourth = s.spawn(|| gateway.send(&four, base));
                model.receive(&two, base, first.join().unwrap().unwrap());
                model.receive(&two, base, second.join().unwrap().unwrap());
                model.receive(&four, base, fourth.join().unwrap().unwrap());
            });
            check(&db, &model.rows);
            assert_eq!(gateway.send(&five, base), Err(ErrorCode::SessionBusy));
            check(&db, &model.rows);
            // A different payload under a saved number is not a retry.
            let mut changed = four.clone();
            changed.value.push(0);
            let response = gateway.send(&changed, base);
            assert!(
                matches!(
                    response,
                    Err(ErrorCode::Invalid)
                        | Ok(GatewayResponse {
                            outcome: mako_sharding::gateway::REJECTED,
                            ..
                        })
                ),
                "{response:?}"
            );
            check(&db, &model.rows);
            model.deliver(&db, &gateway, &one, base);
            model.deliver(&db, &gateway, &two, base);
            model.deliver(&db, &gateway, &three, base);
            model.deliver(&db, &gateway, &four, base + 2);
            model.deliver(&db, &gateway, &two, base);
            model.deliver(&db, &gateway, &six, base + 2);

            // A DB handle retires its own session on close. The disconnected
            // gateway keeps its key, outstanding answers and acknowledged prefix.
            gateway.net = Network::default();
            drop(db);
            db = open(root, &address, false);
            assert_eq!(db.session_limits().unwrap(), limits);
            assert_eq!(
                db.resolve(local).unwrap_err().kind(),
                ErrorKind::SessionExpired
            );
            check(&db, &model.rows);
            for req in [&one, &two, &three, &four, &six] {
                model.deliver(&db, &gateway, req, base);
            }
            // Acknowledge unused 5 along with completed 6.
            model.deliver(&db, &gateway, &seven, base + 6);
            model.deliver(&db, &gateway, &five, base);
            // 7 was an unsuccessful insert. Even after a delete makes room
            // for it, its saved false answer and the missing row must remain.
            model.deliver(&db, &gateway, &eight, base + 6);
            model.deliver(&db, &gateway, &seven, base + 6);
            last = Some(seven);
        }
        db.set_session_limits(SessionLimits {
            idle_ms: 150,
            ..limits
        })
        .unwrap();
        let held = db.transaction();
        held.put(b"held", b"live").unwrap();
        thread::sleep(Duration::from_millis(1100));
        let expired = last.unwrap();
        assert_eq!(gateway.send(&expired, 0), Err(ErrorCode::SessionExpired));
        held.commit().unwrap();
        model.rows.insert(b"held".to_vec(), b"live".to_vec());
        check(&db, &model.rows);

        // Expiry is logged. Reopening cannot resurrect the saved answer or
        // recycle the old number as new work on the now empty key.
        gateway.net = Network::default();
        drop(db);
        let db = open(root, &address, false);
        assert_eq!(db.session_limits().unwrap().idle_ms, 150);
        assert_eq!(gateway.send(&expired, 0), Err(ErrorCode::SessionExpired));
        let fresh = Gateway::new(address);
        assert!(fresh.session.client.id > gateway.session.client.id);
        check(&db, &model.rows);
    });
}
