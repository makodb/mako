use super::*;
use crate::{
    document::{Context, Engine},
    session_options::Options,
    storage::Store,
};

fn config(mode: Bson, data: Document) -> Document {
    doc! {"configureFailPoint":"failCommand", "mode":mode, "data":data, "$db":"admin"}
}

fn engine(enabled: bool) -> Arc<Engine> {
    let options = Options {
        enable_test_commands: enabled,
        ..Options::default()
    };
    Engine::with_session_options(Store::in_memory().unwrap(), options)
}

#[test]
fn only_a_test_engine_can_enable_a_fault_and_other_engines_are_independent() {
    let mut ordinary = Context::new(engine(false)).unwrap();
    let mut active = Context::new(engine(true)).unwrap();
    let mut independent = Context::new(engine(true)).unwrap();
    let configure = config(
        "alwaysOn".into(),
        doc! {"failCommands":["ping"], "errorCode":2},
    );
    assert_eq!(ordinary.execute(&configure, 1).get_i32("code"), Ok(59));
    assert_eq!(active.execute(&configure, 1).get_i64("count"), Ok(0));
    let ping = doc! {"ping":1,"$db":"admin"};
    assert_eq!(active.execute(&ping, 1).get_i32("code"), Ok(2));
    for other in [&mut ordinary, &mut independent] {
        assert_eq!(other.execute(&ping, 1).get_f64("ok"), Ok(1.0));
    }
}

#[test]
fn named_points_have_independent_settings_counters_and_waits() {
    let point = Control::default();
    let primary = doc! {"configureFailPoint":PRIMARY, "mode":{"skip":1}, "$db":"admin"};
    let command = config(
        bson::bson!({"times":1}),
        doc! {"failCommands":["ping"],"errorCode":2},
    );
    for input in [&primary, &command] {
        assert_eq!(
            point
                .configure(input, None, false)
                .unwrap()
                .get_i64("count"),
            Ok(0)
        );
    }
    for data in [
        doc! {"closeConnection": "false"},
        doc! {"failBeforeCommitExceptionCode":0},
        doc! {"failBeforeCommitExceptionCode": i64::MAX},
        doc! {"unrecognized":1},
    ] {
        let mut invalid = primary.clone();
        invalid.insert("data", data);
        assert!(point.configure(&invalid, None, false).is_err());
    }
    assert!(point.commit_fault().unwrap().is_none());
    assert!(point.commit_fault().unwrap().unwrap().close);
    assert!(point.primary.wait(1, Duration::ZERO).unwrap());
    assert!(!point.command.wait(1, Duration::ZERO).unwrap());
    assert_eq!(
        point.select(&doc! {"ping":1}, None).unwrap().unwrap().error,
        Some(2)
    );
    assert!(point.command.reached(1));
    assert!(point.commit_fault().unwrap().is_some());
    assert!(point.primary.reached(2));
    let off = doc! {"configureFailPoint":PRIMARY, "mode":"off", "$db":"admin"};
    {
        let _router = crate::router::Scope::enter(crate::router::Endpoint::FirstRouter);
        assert_eq!(point.configure(&off, None, false).unwrap_err().code, 266);
    }
    assert_eq!(
        point.configure(&off, None, false).unwrap().get_i64("count"),
        Ok(2)
    );
    assert!(point.commit_fault().unwrap().is_none());
}

#[test]
fn each_listener_owns_its_faults_across_connections() {
    let server = engine(true);
    let connect = |endpoint| {
        let mut context = Context::new(server.clone()).unwrap();
        context.endpoint = endpoint;
        context
    };
    let ping = doc! {"ping":1,"$db":"admin"};
    let off = doc! {"configureFailPoint":"failCommand","mode":"off","$db":"admin"};
    let endpoints = [
        Endpoint::Member,
        Endpoint::FirstRouter,
        Endpoint::SecondRouter,
    ];
    for (endpoint, code) in endpoints.into_iter().zip([2, 24, 91]) {
        let arm = config(
            bson::bson!({"times":1}),
            doc! {"failCommands":["ping"], "errorCode":code},
        );
        assert_eq!(connect(endpoint).execute(&arm, 1).get_i64("count"), Ok(0));
    }
    for (endpoint, code) in endpoints.into_iter().zip([2, 24, 91]) {
        assert_eq!(
            connect(endpoint).execute(&ping, 2).get_i32("code"),
            Ok(code)
        );
        assert_eq!(connect(endpoint).execute(&ping, 3).get_f64("ok"), Ok(1.0));
        assert_eq!(connect(endpoint).execute(&off, 4).get_i64("count"), Ok(1));
    }
}

#[test]
fn transaction_labels_depend_on_the_phase_and_allow_explicit_override() {
    let mut ctx = Context::new(engine(true)).unwrap();
    let transient = vec![Bson::String("TransientTransactionError".into())];
    for (command, code, name, labeled) in [
        ("insert", 91, "ShutdownInProgress", true),
        ("insert", 10107, "NotWritablePrimary", true),
        ("insert", 112, "WriteConflict", true),
        ("insert", 251, "NoSuchTransaction", true),
        ("insert", 11601, "Interrupted", false),
        ("aggregate", 50, "MaxTimeMSExpired", false),
        ("abortTransaction", 91, "ShutdownInProgress", false),
        ("abortTransaction", 24, "LockTimeout", true),
        ("commitTransaction", 24, "LockTimeout", true),
        ("commitTransaction", 50, "MaxTimeMSExpired", false),
        ("commitTransaction", 112, "WriteConflict", true),
        ("commitTransaction", 246, "SnapshotUnavailable", true),
        ("commitTransaction", 251, "NoSuchTransaction", true),
        (
            "commitTransaction",
            267,
            "PreparedTransactionInProgress",
            true,
        ),
        ("commitTransaction", 10107, "NotWritablePrimary", false),
    ] {
        let request =
            doc! {command:1, "lsid":{}, "txnNumber":1_i64, "autocommit":false, "$db":"admin"};
        for endpoint in [Endpoint::Member, Endpoint::SecondRouter] {
            ctx.endpoint = endpoint;
            let mut data = doc! {"failCommands":[command],"errorCode":code};
            let arm = config("alwaysOn".into(), data.clone());
            assert_eq!(ctx.execute(&arm, 1).get_f64("ok"), Ok(1.0));
            let reply = ctx.execute(&request, 1);
            assert_eq!(reply.get_i32("code"), Ok(code));
            assert_eq!(reply.get_str("codeName"), Ok(name));
            assert_eq!(
                reply.get_array("errorLabels").ok(),
                labeled.then_some(&transient)
            );
            let plain = doc! {command:1,"lsid":{}, "txnNumber":1_i64, "$db":"admin"};
            assert!(!ctx.execute(&plain, 1).contains_key("errorLabels"));

            data.insert("errorLabels", Vec::<String>::new());
            let suppress = config("alwaysOn".into(), data);
            assert_eq!(ctx.execute(&suppress, 1).get_f64("ok"), Ok(1.0));
            assert!(!ctx.execute(&request, 1).contains_key("errorLabels"));
        }
    }
}

#[test]
fn commit_fault_preserves_no_such_transaction_and_the_requested_retry_label() {
    let point = Control::default();
    let commit = doc! {"commitTransaction":1, "lsid":{}, "txnNumber":1_i64, "autocommit":false, "$db":"admin"};
    for label in [
        "UnknownTransactionCommitResult",
        "TransientTransactionError",
    ] {
        let setup = config(
            bson::bson!({"times":1}),
            doc! {"failCommands":["commitTransaction"], "errorCode":251, "errorLabels":[label]},
        );
        point.configure(&setup, None, false).unwrap();
        let Decision::Reply(reply) = point.before(&commit, None, false).unwrap() else {
            panic!("expected an injected commit failure");
        };
        assert_eq!(reply.get_f64("ok"), Ok(0.0));
        assert_eq!(reply.get_i32("code"), Ok(251));
        assert_eq!(reply.get_str("codeName"), Ok("NoSuchTransaction"));
        assert_eq!(
            reply.get_array("errorLabels").unwrap(),
            &[Bson::from(label)]
        );
        assert!(matches!(
            point.before(&commit, None, false).unwrap(),
            Decision::Proceed(None)
        ));
    }
}

#[test]
fn discovery_controls_match_only_the_legacy_hello_alias_and_named_application() {
    for (configured, actual) in [("isMaster", "ismaster"), ("ismaster", "isMaster")] {
        let point = Control::default();
        let setup = config(
            bson::bson!({"times":1}),
            doc! {"failCommands":[configured],"appName":"loggingClient","closeConnection":true},
        );
        point.configure(&setup, None, false).unwrap();
        let greeting = |name: &str, app: &str| {
            doc! {name:1,"client":{"application":{"name":app}},"$db":"admin"}
        };
        for excluded in [
            greeting(actual, "different"),
            greeting("hello", "loggingClient"),
            greeting("ISMASTER", "loggingClient"),
            doc! {actual:1,"$db":"admin"},
        ] {
            assert!(matches!(
                point.before(&excluded, None, false).unwrap(),
                Decision::Proceed(None)
            ));
        }
        let request = greeting(actual, "loggingClient");
        assert!(matches!(
            point.before(&request, None, false).unwrap(),
            Decision::Disconnect
        ));
        assert!(matches!(
            point.before(&request, None, false).unwrap(),
            Decision::Proceed(None)
        ));
    }
}

#[test]
fn install_is_atomic_and_invalid_replacements_do_not_change_the_remaining_action() {
    let point = Control::default();
    let data = doc! {"failCommands":["find"],"appName":"worker","errorCode":2};
    point
        .configure(&config(bson::bson!({"times":1}), data.clone()), None, false)
        .unwrap();
    for invalid in [
        config(bson::bson!({"times":0}), data.clone()),
        config(
            "alwaysOn".into(),
            doc! {"failCommands":["find"],"blockConnection":true},
        ),
        config(
            "alwaysOn".into(),
            doc! {"failCommands":["find"],"threadName":"unimplemented"},
        ),
        config("alwaysOn".into(), doc! {"failCommands":[1]}),
        doc! {"configureFailPoint":"failCommand","mode":"off","$db":"db"},
    ] {
        assert!(point.configure(&invalid, None, false).is_err());
    }
    assert!(point
        .select(&doc! {"find": "items"}, None)
        .unwrap()
        .is_none());
    assert!(point
        .select(&doc! {"find": "items"}, Some("second"))
        .unwrap()
        .is_none());
    assert!(point
        .select(&doc! {"ping": 1}, Some("worker"))
        .unwrap()
        .is_none());
    let first = point
        .select(&doc! {"find": "items"}, Some("worker"))
        .unwrap()
        .unwrap();
    assert_eq!(first.error, Some(2));
    assert!(point
        .select(&doc! {"find": "items"}, Some("worker"))
        .unwrap()
        .is_none());
    assert!(point.command.reached(1));
    assert!(!point.command.reached(2));
}

#[test]
fn concurrent_clients_spend_each_entry_once_and_wake_the_waiter() {
    let control = Control::default();
    let finite = config(
        bson::bson!({"times":37}),
        doc! {"failCommands":["insert"], "errorCode":2},
    );
    control.configure(&finite, None, false).unwrap();
    std::thread::scope(|threads| {
        let pending = threads.spawn(|| control.command.wait(37, Duration::from_secs(5)).unwrap());
        let clients: Vec<_> = (0..6)
            .map(|_| {
                threads.spawn(|| {
                    (0..50)
                        .filter(|_| {
                            control
                                .select(&doc! {"insert": "items"}, None)
                                .unwrap()
                                .is_some()
                        })
                        .count()
                })
            })
            .collect();
        assert_eq!(
            clients
                .into_iter()
                .map(|c| c.join().unwrap())
                .sum::<usize>(),
            37
        );
        assert!(pending.join().unwrap());
    });
    let disabled = control
        .configure(&config("off".into(), doc! {}), None, false)
        .unwrap();
    assert_eq!(disabled.get_i64("count"), Ok(37));
}

#[test]
fn selected_action_is_stable_while_the_next_generation_is_installed() {
    let control = Control::default();
    let first = config(
        "alwaysOn".into(),
        doc! {"failCommands":["insert"],"writeConcernError":{"code":91}, "errorLabels":[]},
    );
    control.configure(&first, None, false).unwrap();
    let pending = control
        .select(&doc! {"insert": "items"}, None)
        .unwrap()
        .unwrap();
    let second = config(
        "alwaysOn".into(),
        doc! {"failCommands":["insert"],"errorCode":2, "closeConnection":true},
    );
    control.configure(&second, None, false).unwrap();
    let mut reply = doc! {"ok":1.0,"n":1, "errorLabels":["old"]};
    pending.finish(&mut reply);
    assert_eq!(reply, doc! {"ok":1.0,"n":1,"writeConcernError":{"code":91}});
    let current = control
        .select(&doc! {"insert": "items"}, None)
        .unwrap()
        .unwrap();
    assert!(matches!(
        current.apply(&doc! {}).unwrap(),
        Decision::Disconnect
    ));
}

#[test]
fn write_concern_faults_require_a_collection_output_before_consuming_a_skip_or_entry() {
    let control = Control::default();
    let configure = config(
        bson::bson!({"skip": 1}),
        doc! {"failCommands": ["aggregate", "mapReduce", "mapreduce"],
        "writeConcernError": {"code": 79, "errmsg": "acknowledgment"}},
    );
    control.configure(&configure, None, false).unwrap();
    for read in [
        doc! {"aggregate": "items", "pipeline": [], "$db": "db"},
        doc! {"aggregate": "items", "pipeline": [{"$match": {"x": 1}}], "$db": "db"},
        doc! {"aggregate": "items", "pipeline": [{"$out": "tmp"}], "explain": true, "$db": "db"},
        doc! {"mapReduce": "items", "out": {"inline": 1}, "$db": "db"},
    ] {
        assert!(control.select(&read, None).unwrap().is_none());
    }
    let skipped = doc! {"aggregate": "items", "pipeline": [{"$out": "tmp"}], "$db": "db"};
    assert!(control.select(&skipped, None).unwrap().is_none());
    assert!(!control.command.reached(1));
    for write in [
        skipped,
        doc! {"aggregate": "items", "pipeline": [{"$match": {}}, {"$merge": "tmp"}], "$db": "db"},
        doc! {"mapReduce": "items", "out": "tmp", "$db": "db"},
        doc! {"mapreduce": "items", "out": {"replace": "tmp"}, "$db": "db"},
        doc! {"mapReduce": "items", "out": {"merge": "tmp"}, "$db": "db"},
        doc! {"mapReduce": "items", "out": {"reduce": "tmp"}, "$db": "db"},
    ] {
        let action = control.select(&write, None).unwrap().expect("output write");
        let mut reply = doc! {"ok": 1.0};
        action.finish(&mut reply);
        assert_eq!(
            reply
                .get_document("writeConcernError")
                .unwrap()
                .get_i32("code"),
            Ok(79)
        );
    }
    assert!(control.command.reached(6));
    assert!(!control.command.reached(7));
}
