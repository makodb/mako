//! Compare records built before and after reopening the durable index.
use crate::{
    document::{Context, Engine},
    storage::Store,
};
use bson::{doc, Document};

fn command(ctx: &mut Context, mut request: Document) -> Document {
    request.insert("$db", "locale");
    let reply = ctx.execute(&request, 1);
    assert_eq!(reply.get_f64("ok"), Ok(1.0), "{request:?}: {reply:?}");
    reply
}

#[test]
fn collated_view_keeps_its_own_order_and_dependencies_after_reopen() {
    let path = tempfile::tempdir().unwrap();
    let open = || Context::new(Engine::new(Store::open(path.path()).unwrap())).unwrap();
    let en = doc! {"locale":"en","strength":1};
    {
        let mut ctx = open();
        command(
            &mut ctx,
            doc! {"insert":"base","documents":[
                {"_id":"A","word":"é"}, {"_id":"a","word":"E"}, {"_id":"z","word":"other"}
            ]},
        );
        command(
            &mut ctx,
            doc! {"create":"selected","viewOn":"base","collation":&en,
            "pipeline":[{"$match":{"word":"e"}}]},
        );
        command(
            &mut ctx,
            doc! {"create":"child","viewOn":"selected","collation":&en},
        );
        command(&mut ctx, doc! {"create":"binary","viewOn":"base"});
    }
    {
        let mut ctx = open();
        let count = ctx.execute(
            &doc! {"count":"child","query":{"_id":"a"},"$db":"locale"},
            1,
        );
        assert_eq!(count.get_i32("ok"), Ok(1));
        assert_eq!(count.get_i32("n"), Ok(2));
        let conflict = ctx.execute(
            &doc! {"collMod":"selected","viewOn":"binary","$db":"locale"},
            1,
        );
        assert_eq!(conflict.get_i32("code"), Ok(167));
        let bad = ctx.execute(
            &doc! {"find":"selected","collation":{"locale":"simple"},"$db":"locale"},
            1,
        );
        assert_eq!(bad.get_i32("code"), Ok(167));
    }
    let mut ctx = open();
    let found = command(
        &mut ctx,
        doc! {"find":"child","filter":{"_id":"a"},"hint":"_id_"},
    );
    assert_eq!(found["cursor"]["firstBatch"].as_array().unwrap().len(), 2);
    let binary = command(&mut ctx, doc! {"count":"base","query":{"_id":"a"}});
    assert_eq!(binary.get_i32("n"), Ok(1));
}

#[test]
fn collated_partial_index_preserves_membership_and_unique_keys_after_reopen() {
    let path = tempfile::tempdir().unwrap();
    let open = || Context::new(Engine::new(Store::open(path.path()).unwrap())).unwrap();
    let locale = doc! {"locale": "en", "strength": 1, "numericOrdering": true};
    let insert = |ctx: &mut Context, id: i32, value: &str, flag: &str| {
        command(
            ctx,
            doc! {"insert":"items","documents":[{"_id":id,"k":value,"flag":flag}]},
        )
    };
    {
        let mut ctx = open();
        assert_eq!(insert(&mut ctx, 1, "café02", "On").get_i32("n"), Ok(1));
        assert_eq!(insert(&mut ctx, 2, "CAFE2", "off").get_i32("n"), Ok(1));
        let built = command(
            &mut ctx,
            doc! {"createIndexes":"items","indexes":[
                {"name":"enabled","key":{"k":1},"collation": &locale,"unique":true,
                 "partialFilterExpression":{"flag":"on"}},
                {"name":"plain","key":{"k":1}}
            ]},
        );
        assert_eq!(built.get_i32("numIndexesAfter"), Ok(3));
        assert_eq!(insert(&mut ctx, 3, "a10", "on").get_i32("n"), Ok(1));
    }
    {
        let mut ctx = open();
        let collision = insert(&mut ctx, 4, "Cafe2", "ON");
        let error = collision.get_array("writeErrors").unwrap()[0]
            .as_document()
            .unwrap();
        assert_eq!(error.get_i32("code"), Ok(11000));
        assert_eq!(
            error.get_document("collation").unwrap().get_str("version"),
            Ok("57.1")
        );
        assert_eq!(
            error.get_array("hexEncoded").unwrap(),
            &[bson::Bson::Boolean(true)]
        );
        let lookup = command(
            &mut ctx,
            doc! {"find":"items","filter":{"flag":"on","k":"CAFE2"},
            "hint":"enabled","collation":&locale},
        );
        let batch = lookup
            .get_document("cursor")
            .unwrap()
            .get_array("firstBatch")
            .unwrap();
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].as_document().unwrap().get_i32("_id"), Ok(1));
        let changed = command(
            &mut ctx,
            doc! {"update":"items","updates":[
                {"q":{"_id":1},"u":{"$set":{"flag":"Off"}}}
            ]},
        );
        assert_eq!(changed.get_i32("nModified"), Ok(1));
        assert_eq!(insert(&mut ctx, 4, "Cafe2", "ON").get_i32("n"), Ok(1));
    }
    let mut ctx = open();
    let count = command(
        &mut ctx,
        doc! {"count":"items","query":{"k":"café2"},"collation":locale},
    );
    assert_eq!(count.get_i32("n"), Ok(3));
    let binary = command(
        &mut ctx,
        doc! {"count":"items","query":{"k":"CAFE2"},"hint":"plain"},
    );
    assert_eq!(binary.get_i32("n"), Ok(1));
    assert_eq!(
        command(&mut ctx, doc! {"validate":"items"}).get_bool("valid"),
        Ok(true)
    );
}

#[test]
fn collection_default_survives_long_key_comparisons_rebuild_and_restart() {
    let path = tempfile::tempdir().unwrap();
    let open = || Context::new(Engine::new(Store::open(path.path()).unwrap())).unwrap();
    // All terms agree beyond the stored prefix of a tree entry. The index
    // must reconstruct the locale key from the retained BSON to break ties.
    let prefix = "e".repeat(9100);
    let id = |suffix: &str| doc! {"value": format!("{prefix}{suffix}")};
    let alias = id("Café002");
    {
        let mut ctx = open();
        command(
            &mut ctx,
            doc! {"create":"rows","collation":{
                "locale":"en","strength":1,"numericOrdering":true
            }},
        );
        let wrote = command(
            &mut ctx,
            doc! {"insert":"rows","documents":[
                {"_id":id("cafe10"),"n":10}, {"_id":id("CAFE2"),"n":2}
            ]},
        );
        assert_eq!(wrote.get_i32("n"), Ok(2));
        let failed = command(
            &mut ctx,
            doc! {"insert":"rows","documents":[{"_id":&alias}]},
        );
        assert_eq!(
            failed.get_array("writeErrors").unwrap()[0]["code"].as_i32(),
            Some(11000)
        );
    }
    {
        let mut ctx = open();
        let found = command(&mut ctx, doc! {"find":"rows","filter":{"_id":&alias}});
        assert_eq!(
            found["cursor"]["firstBatch"].as_array().unwrap()[0]["n"].as_i32(),
            Some(2)
        );
        let binary = command(
            &mut ctx,
            doc! {"count":"rows","query":{"_id":&alias},
            "collation":{"locale":"simple"}},
        );
        assert_eq!(binary.get_i32("n"), Ok(0));
        command(&mut ctx, doc! {"reIndex":"rows"});
        command(
            &mut ctx,
            doc! {"insert":"rows","documents":[{"_id":id("CAFE3"),"n":3}]},
        );
        let sorted = command(
            &mut ctx,
            doc! {"find":"rows","sort":{"_id":1},
            "projection":{"n":1,"_id":0},"showRecordId":true},
        );
        let batch = sorted["cursor"]["firstBatch"].as_array().unwrap();
        assert_eq!(
            batch
                .iter()
                .map(|d| d["n"].as_i32().unwrap())
                .collect::<Vec<_>>(),
            [2, 3, 10]
        );
        assert_eq!(batch[1]["$recordId"].as_i64(), Some(4));
    }
    let mut ctx = open();
    let removed = command(
        &mut ctx,
        doc! {"delete":"rows","deletes":[{"q":{"_id":alias},"limit":1}]},
    );
    assert_eq!(removed.get_i32("n"), Ok(1));
    assert_eq!(
        command(&mut ctx, doc! {"validate":"rows"}).get_bool("valid"),
        Ok(true)
    );
}
