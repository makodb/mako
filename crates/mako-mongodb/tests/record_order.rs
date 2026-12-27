//! Storage record identity must not reorder equal secondary keys when the BSON
//! ObjectId generator crosses its 24-bit counter boundary.
use bson::{doc, oid::ObjectId};
use mako_mongodb::{
    document::{Context, Engine},
    storage::Store,
};
use std::sync::Arc;

#[test]
fn object_id_counter_wrap_does_not_reorder_indexed_partial_writes() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let engine = Engine::new(Arc::clone(&store));
    let mut context = Context::new(engine).unwrap();
    assert_eq!(
        context
            .execute(&doc! {"create":"rows","$db":"statement_scans"}, 1)
            .get_f64("ok"),
        Ok(1.0)
    );
    // This separate test executable owns its ObjectId generator. Drive it to
    // the last eight counter values so the inserts cross the boundary. No clock,
    // stored record, or production code is patched for this reproduction.
    let mut attempts = 0;
    loop {
        let bytes = ObjectId::new().bytes();
        attempts += 1;
        if bytes[9..] == [0xff, 0xff, 0xf7] {
            break;
        }
        assert!(
            attempts <= 1 << 24,
            "ObjectId counter never reached boundary"
        );
    }
    let documents: Vec<_> = [4, 1, 7, 2, 9, 5, 0, 11, 3, 8, 6, 10]
        .into_iter()
        .map(|i| doc! {"_id":i,"n":i%4-1,"m":i%5,"mark":1,"hits":0})
        .collect();
    let inserted = context.execute(
        &doc! {"insert":"rows","documents":documents,"$db":"statement_scans"},
        1,
    );
    assert_eq!(inserted.get_i32("n"), Ok(12));
    eprintln!("ObjectId boundary after {attempts} calls");
    let indexed = context.execute(&doc! {"createIndexes":"rows","indexes":[{"key":{"n":-1},"name":"n_idx"}],"$db":"statement_scans"}, 1);
    assert_eq!(indexed.get_f64("ok"), Ok(1.0));
    let query = doc! {"$or":[{"n":{"$lt":0}},{"n":{"$gt":1}}]};
    let scan = context.execute(
        &doc! {"find":"rows","filter":&query,"hint":"n_idx","$db":"statement_scans"},
        1,
    );
    eprintln!("Hinted scan: {scan:?}");
    let ids: Vec<_> = scan
        .get_document("cursor")
        .unwrap()
        .get_array("firstBatch")
        .unwrap()
        .iter()
        .map(|row| row.as_document().unwrap().get_i32("_id").unwrap())
        .collect();
    assert_eq!(ids, [7, 11, 3, 4, 0, 8]);
    let result = context.execute(&doc! {"update":"rows","updates":[{"q":query,"u":[{"$set":{"out":{"$divide":[1,{"$subtract":["$m",2]}]},"n":{"$add":["$n",1]}}}],"multi":true,"hint":"n_idx"}],"$db":"statement_scans"},1);
    let stored = context.execute(
        &doc! {"find":"rows","sort":{"_id":1},"$db":"statement_scans"},
        1,
    );
    eprintln!("Write result: {result:?}\nStored result: {stored:?}");
    assert_eq!(
        result.get_array("writeErrors").unwrap()[0]
            .as_document()
            .unwrap()
            .get_i32("code"),
        Ok(2)
    );
    assert!(
        stored
            .get_document("cursor")
            .unwrap()
            .get_array("firstBatch")
            .unwrap()
            .iter()
            .all(|row| !row.as_document().unwrap().contains_key("out")),
        "later equal-key records were updated before the first inserted match failed"
    );
}
