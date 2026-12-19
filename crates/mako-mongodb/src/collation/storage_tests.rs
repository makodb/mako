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
