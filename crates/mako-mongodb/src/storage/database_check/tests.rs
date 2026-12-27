use super::*;
use crate::{operation::Registry, storage::RECORD_LOCATOR_ID_KIND};

fn scan(store: &Store, worker: &mut Worker, mode: Mode) -> Result<u64> {
    store.read_transaction(worker, |tx| {
        let uuid = tx.catalog_entry("check", "rows")?.unwrap().uuid;
        let check = Check {
            db: "check".into(),
            single: true,
            targets: vec![CollectionId {
                name: "rows".into(),
                uuid,
            }],
            options: Options {
                mode,
                index: "a_1".into(),
                ..Default::default()
            },
        };
        let batch = tx.check_batch(
            &check,
            &check.targets[0],
            &Position::default(),
            &AtomicBool::new(false),
        )?;
        Ok(batch.count)
    })
}

#[test]
fn dbcheck_recomputes_index_keys_and_verifies_both_locator_directions() {
    for damage in 0..3 {
        let store = Store::in_memory().unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.insert("check", "rows", &doc! {"_id":1,"a":[2,3]})
            })
            .unwrap();
        let index = crate::index_spec::normalize(&doc! {"key":{"a":1},"name":"a_1"}).unwrap();
        store
            .create_indexes(&mut worker, "check", "rows", &[index])
            .unwrap();
        assert_eq!(scan(&store, &mut worker, Mode::Data).unwrap(), 1);
        assert_eq!(scan(&store, &mut worker, Mode::Missing).unwrap(), 3);
        assert_eq!(scan(&store, &mut worker, Mode::Extra).unwrap(), 2);
        store
            .transaction(&mut worker, |tx| {
                let meta = tx.catalog_entry("check", "rows")?.unwrap();
                let mut key = tx.key_for_record(&meta, &Bson::Int32(1))?;
                match damage {
                    0 => tx.inner.put(
                        tx.table,
                        &key,
                        &crate::codec::encode(&doc! {"_id":1,"a":[2,4]})?,
                    )?,
                    1 => {
                        key[0] = RECORD_LOCATOR_ID_KIND;
                        tx.inner.put(tx.table, &key, &[0; 12])?;
                    }
                    _ => {
                        let reverse = tx.record_locator(&key, false)?.unwrap();
                        tx.inner.delete(tx.table, &reverse)?;
                    }
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(scan(&store, &mut worker, Mode::Data).unwrap(), 1);
        assert_eq!(
            scan(&store, &mut worker, Mode::Missing).unwrap_err().code,
            301
        );
        assert!(scan(&store, &mut worker, Mode::Extra).is_err());
    }
}

#[test]
fn dbcheck_queued_operations_have_independent_interrupts_and_no_socket() {
    let registry = Registry::new("test".into());
    let client = registry.connect(17, None).unwrap();
    let _request = client
        .begin(&doc! {"dbCheck":"rows","$db":"check"})
        .unwrap();
    let queued = Background::register("dbCheck").unwrap();
    let running = Background::register("dbCheck").unwrap();
    let clients = registry.client_counts().unwrap();
    assert_eq!((clients.current, clients.active), (1, 1));
    assert_eq!(registry.snapshot(false).unwrap().len(), 1);
    assert_eq!(registry.snapshot(true).unwrap().len(), 3);
    {
        let _scope = running.enter();
        running
            .scan("check.rows".into(), doc! {"dbcheck":"check.rows"}, Some(10))
            .unwrap();
        running.advance(3).unwrap();
        let jobs = registry.snapshot(true).unwrap();
        let active = jobs
            .iter()
            .find(|job| job.get_str("ns") == Ok("check.rows"))
            .unwrap();
        let pending = jobs.iter().find(|job| job.get_str("ns") == Ok("")).unwrap();
        assert!(!active.contains_key("connectionId"));
        assert_eq!(
            active.get_document("progress").unwrap(),
            &doc! {"done":3_i64,"total":10_i64}
        );
        registry
            .interrupt(pending.get_i32("opid").unwrap() as u32)
            .unwrap();
        crate::operation::check_wait().unwrap();
    }
    drop(running);
    {
        let _scope = queued.enter();
        assert_eq!(crate::operation::check_wait().unwrap_err().code, 11601);
    }
    drop(queued);
    crate::operation::check_wait().unwrap();
    assert_eq!(registry.snapshot(true).unwrap().len(), 1);
    let waiting = Background::register("dbCheck").unwrap();
    let _scope = waiting.enter();
    registry.interrupt_all();
    assert_eq!(crate::operation::check_wait().unwrap_err().code, 11600);
}
