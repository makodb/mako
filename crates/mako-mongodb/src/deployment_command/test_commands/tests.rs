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
    assert!(point.select("find", None).unwrap().is_none());
    assert!(point.select("find", Some("second")).unwrap().is_none());
    assert!(point.select("ping", Some("worker")).unwrap().is_none());
    let first = point.select("find", Some("worker")).unwrap().unwrap();
    assert_eq!(first.error, Some(2));
    assert!(point.select("find", Some("worker")).unwrap().is_none());
    assert!(point.reached(1));
    assert!(!point.reached(2));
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
        let pending = threads.spawn(|| control.wait(37, Duration::from_secs(5)).unwrap());
        let clients: Vec<_> = (0..6)
            .map(|_| {
                threads.spawn(|| {
                    (0..50)
                        .filter(|_| control.select("insert", None).unwrap().is_some())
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
    let pending = control.select("insert", None).unwrap().unwrap();
    let second = config(
        "alwaysOn".into(),
        doc! {"failCommands":["insert"],"errorCode":2, "closeConnection":true},
    );
    control.configure(&second, None, false).unwrap();
    let mut reply = doc! {"ok":1.0,"n":1, "errorLabels":["old"]};
    pending.finish(&mut reply);
    assert_eq!(reply, doc! {"ok":1.0,"n":1,"writeConcernError":{"code":91}});
    let current = control.select("insert", None).unwrap().unwrap();
    assert!(matches!(
        current.apply(&doc! {}).unwrap(),
        Decision::Disconnect
    ));
}
