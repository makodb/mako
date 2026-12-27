use super::*;
use crate::document::{Context, Engine};

fn execute(context: &mut Context, mut command: Document) -> Document {
    if !command.contains_key("$db") {
        command.insert("$db", "events");
    }
    let reply = context.execute(&command, 1);
    assert_eq!(reply.get_f64("ok"), Ok(1.0), "{command:?} {reply:?}");
    reply
}

#[test]
fn profiler_note_requires_a_previous_filter_in_the_same_database() {
    let mut ctx = Context::new(Engine::new(Store::in_memory().unwrap())).unwrap();
    let setup = execute(&mut ctx, doc! {"profile":1, "filter":{"op":"query"}});
    let other = execute(&mut ctx, doc! {"profile":0, "$db":"neighbor"});
    let clear = execute(&mut ctx, doc! {"profile":1, "filter":"unset"});
    let again = execute(&mut ctx, doc! {"profile":0, "filter":"unset"});
    for reply in [setup, other, again] {
        assert!(!reply.contains_key("filter"));
        assert!(!reply.contains_key("note"));
    }
    assert!(clear.get_document("filter").is_ok());
    assert!(clear.get_str("note").is_ok_and(|value| !value.is_empty()));
}

fn history(context: &mut Context) -> Vec<Bson> {
    execute(context, doc! {"profile":0});
    execute(context, doc! {"find":COLLECTION})
        .get_document("cursor")
        .unwrap()
        .get_array("firstBatch")
        .unwrap()
        .clone()
}

#[test]
fn a_stale_sample_cannot_write_into_a_replacement() {
    let store = Store::in_memory().unwrap();
    let engine = Engine::new(store.clone());
    let mut context = Context::new(engine.clone()).unwrap();
    let profiler = engine.profiling().0;
    execute(&mut context, doc! {"profile":2});
    let cmd = doc! {"find":"items","$db":"events"};
    let event = profiler.command(&cmd).unwrap();
    execute(&mut context, doc! {"dropDatabase":1});
    execute(&mut context, doc! {"profile":2});
    drop(context);
    {
        let mut worker = store.attach_worker().unwrap();
        event.complete(&store, &mut worker, &cmd, &doc! {"ok":1.0});
    }
    let mut context = Context::new(engine).unwrap();
    assert!(history(&mut context).is_empty());
}

#[test]
fn reads_during_backup_do_not_wait_for_a_profiler_write() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let mut context = Context::new(Engine::new(store)).unwrap();
    execute(
        &mut context,
        doc! {"insert":"items","documents":[{"_id":5}]},
    );
    execute(&mut context, doc! {"profile":2});
    execute(&mut context, doc! {"fsync":1,"lock":true,"$db":"admin"});
    let reply = execute(&mut context, doc! {"find":"items","maxTimeMS":3000});
    assert_eq!(
        reply
            .get_document("cursor")
            .unwrap()
            .get_array("firstBatch")
            .unwrap()
            .len(),
        1
    );
    execute(&mut context, doc! {"fsyncUnlock":1,"$db":"admin"});
    execute(&mut context, doc! {"find":"items","comment":"unlocked"});
    let rows = history(&mut context);
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0]
            .as_document()
            .unwrap()
            .get_document("command")
            .unwrap()
            .get_str("comment"),
        Ok("unlocked")
    );
}

#[test]
fn diagnostic_writes_evict_only_old_samples_and_reopen_without_an_id_index() {
    let dir = tempfile::tempdir().unwrap();
    {
        let mut context = Context::new(Engine::new(Store::open(dir.path()).unwrap())).unwrap();
        execute(
            &mut context,
            doc! {"create":COLLECTION,"capped":true,"size":65536,"max":2},
        );
        execute(&mut context, doc! {"profile":2});
        for n in 0..8 {
            execute(&mut context, doc! {"find":"items","comment":n});
        }
    }
    let mut context = Context::new(Engine::new(Store::open(dir.path()).unwrap())).unwrap();
    assert_eq!(
        execute(&mut context, doc! {"profile":-1}).get_i32("was"),
        Ok(0)
    );
    let rows = history(&mut context);
    assert_eq!(rows.len(), 2);
    for (i, row) in rows.iter().enumerate() {
        let row = row.as_document().unwrap();
        assert!(!row.contains_key("_id"));
        assert_eq!(
            row.get_document("command").unwrap().get_i32("comment"),
            Ok(6 + i as i32)
        );
    }
    let validation = execute(&mut context, doc! {"validate":COLLECTION,"full":true});
    assert_eq!(validation.get_bool("valid"), Ok(true));
    assert_eq!(validation.get_i32("nIndexes"), Ok(0));
}
