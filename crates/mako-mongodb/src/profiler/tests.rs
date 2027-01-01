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
fn profiler_note_covers_filter_changes_and_previous_settings_in_one_database() {
    // profile.note / profile.note_change and profile.null_filter. The note
    // covers installation and removal, while filter reports only prior state.
    let mut ctx = Context::new(Engine::new(Store::in_memory().unwrap())).unwrap();
    let filter = doc! {"millis":{"$gt":37}};
    let setup = execute(
        &mut ctx,
        doc! {"profile":1, "filter":&filter,"slowms":73,"sampleRate":0.25},
    );
    let other = execute(&mut ctx, doc! {"profile":0, "$db":"neighbor"});
    let rejected = ctx.execute(
        &doc! {"profile":0,"filter":null,"slowms":15,"sampleRate":0.5,"$db":"events"},
        1,
    );
    assert_eq!(rejected.get_i32("code"), Ok(2));
    let query = execute(&mut ctx, doc! {"profile":-1});
    assert_eq!(query.get_i32("was"), Ok(1));
    assert_eq!(query.get_i32("slowms"), Ok(73));
    assert_eq!(query.get_f64("sampleRate"), Ok(0.25));
    let clear = execute(&mut ctx, doc! {"profile":1, "filter":"unset"});
    let again = execute(&mut ctx, doc! {"profile":0, "filter":"unset"});
    let clean = execute(&mut ctx, doc! {"profile":-1});
    for reply in [other, clean] {
        assert!(!reply.contains_key("filter"));
        assert!(!reply.contains_key("note"));
    }
    for reply in [&setup, &again] {
        assert!(!reply.contains_key("filter"));
    }
    for reply in [&query, &clear] {
        assert_eq!(reply.get_document("filter"), Ok(&filter));
    }
    for reply in [setup, query, clear, again] {
        let note = reply.get_str("note").unwrap();
        for term in ["filter", "slowms", "sampleRate"] {
            assert!(note.contains(term), "{note}");
        }
    }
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
