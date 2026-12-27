"""Test $out with the destination read back after each replacement."""
from bson import BSON
from pymongo.errors import OperationFailure

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline

DB = "out_probe"
OTHER = "out_probe_other"


def output(target="result"):
    return {"$out": target}


def cases():
    for i, target in enumerate([
        None, True, 1, [], {}, {"coll": "result"}, {"db": DB}, {"db": 1, "coll": "result"},
        {"coll": 1}, {"coll": "result", "x": 0}, "bad$", "", ".a", "x\x00b", "system.foo",
        *[{"db": db, "coll": "result"} for db in ("admin", "config", "local", "", "out.probe", None)],
        {"db": DB, "coll": None}, {"db": DB, "coll": "result", "timeseries": 5},
    ]):
        yield f"validation-{i}", aggregate([output(target)]), []
    yield "placement", aggregate([output(), {"$match": {}}]), []
    yield "twice", aggregate([output(), output()]), []
    yield "lookup", aggregate([{"$lookup": {"from": "left", "as": "found", "pipeline": [output()]}}]), []
    yield "union", aggregate([{"$unionWith": {"coll": "left", "pipeline": [output()]}}]), []
    for i, stages in enumerate([
        [], [{"$sort": {"_id": -1}}], [{"$match": {"k": {"$gte": 2}}}],
        [{"$project": {"value": {"$multiply": [3, "$k"]}}}],
        [{"$group": {"_id": "$k", "n": {"$sum": 1}}}, {"$sort": {"_id": 1}}],
        [{"$sort": {"_id": -1}}, {"$limit": 2}],
        [{"$match": {"_id": -1}}], [{"$unionWith": "other"}],
        [{"$project": {"_id": 1, "keys": {"$range": [0, "$k"]}}}, {"$limit": 2}],
    ]):
        for batch in (0, 1, 101):
            target = "result" if batch != 1 else {"db": DB, "coll": "result"}
            yield f"write-{i}-{batch}", aggregate([*stages, output(target)], batch), []
            # The two stores use different physical orders. Check retained rows in
            # explicit key order. The descending top-two case also verifies sorting.
            yield f"verify-{i}-{batch}", aggregate([{"$sort": {"_id": 1}}], 1, "result"), []
    for i, opts in enumerate([{"apiVersion": "1", "apiStrict": True}, {"writeConcern": {"w": 1}},
                              {"allowDiskUse": False}, {"hint": "_id_"}, {"hint": "missing"}]):
        yield f"options-{i}", aggregate([output()], 1, **opts), []
    for batch in (0, 1):
        yield f"view-target-{batch}", aggregate([output("active")], batch), []
        yield f"expression-error-{batch}", aggregate([{"$set": {"k": {"$divide": [1, "$zero"]}}}, output()], batch), []
        yield f"preserved-{batch}", aggregate([], 1, "result"), []
        yield f"view-source-{batch}", aggregate([output()], batch, "active"), []
        yield f"view-result-{batch}", aggregate([], 1, "result"), []
        yield f"documents-{batch}", aggregate([{"$documents": [{"_id": 7, "v": "literal"}]}, output()], batch, 1), []
        yield f"literal-result-{batch}", aggregate([], 1, "result"), []
    for i, bypass in enumerate(["true", 1, 0, None, {}, []]):
        yield f"bypass-{i}", aggregate([output()], 1, bypassDocumentValidation=bypass), []
        yield f"read-bypass-{i}", aggregate([{"$limit": 1}], 1, bypassDocumentValidation=bypass), []
    yield "deferred", aggregate([output()], 0), [
        {"insert": "result", "documents": [{"_id": 44}]},
        {"insert": "left", "documents": [{"_id": 5, "k": 4, "zero": 0}]}]
    yield "after-deferred", aggregate([], 1, "result"), []
    yield "missing-source", aggregate([output()], 1, "absent"), []
    yield "empty-result", aggregate([], 1, "result"), []
    yield "self", aggregate([{"$match": {"k": 2}}, output("left")], 1), []
    yield "after-self", aggregate([], 1, "left"), []


def capture(address, client):
    setup = [
        {"dropDatabase": 1},
        {"insert": "left", "documents": [{"_id": i, "k": i, "zero": 0} for i in (1, 2, 3)]},
        {"insert": "other", "documents": [{"_id": 4, "k": 1}]},
        {"create": "active", "viewOn": "left", "pipeline": [{"$match": {"k": 2}}]},
    ]
    return capture_pipeline(address, client, DB, setup, cases())


def lifecycle(address, client):
    with client(address) as connection:
        db = connection[DB]
        target = connection[OTHER]
        connection.drop_database(OTHER)
        db.source.insert_many([{"_id": n, "v": n} for n in range(145)])
        target.create_collection("sink", validator={"v": {"$gte": 0}})
        sink = target.sink
        sink.create_index("v", unique=True)
        sink.insert_one({"_id": -1, "v": 99})
        stage = output({"db": OTHER, "coll": "sink"})

        def identity():
            info, = target.list_collections(filter={"name": "sink"})
            assert info["options"]["validator"] == {"v": {"$gte": 0}}
            assert sink.index_information()["v_1"]["unique"]
            assert target.list_collection_names() == ["sink"]
            return info["info"]["uuid"]

        original = identity()
        cursor = db.command(aggregate([stage], 0, "source"))["cursor"]
        assert cursor["id"] and cursor["firstBatch"] == []
        assert identity() == original
        db.command({"killCursors": "source", "cursors": [cursor["id"]]})
        assert identity() == original and list(sink.find()) == [{"_id": -1, "v": 99}]
        for change, code in [({"v": 0}, 11000), ({"_id": 1}, 11000), ({"v": -1}, 121)]:
            try:
                list(db.source.aggregate([{"$set": change}, stage]))
                raise AssertionError("invalid output was committed")
            except OperationFailure as error:
                assert error.code == code, error.details
            assert identity() == original
            assert list(sink.find()) == [{"_id": -1, "v": 99}]
        assert list(db.source.aggregate([stage])) == []
        assert identity() != original
        assert list(sink.find().sort("_id")) == list(db.source.find().sort("_id"))
        assert list(db.source.aggregate([{"$match": {"_id": 0}}, {"$set": {"v": -1}}, stage],
                                        bypassDocumentValidation=True)) == []
        assert list(sink.find()) == [{"_id": 0, "v": -1}]
        identity()
        return BSON.encode({"rows": list(sink.find())})


def out_cases(addresses, client):
    count = compare_pipeline(addresses, client, capture)
    left, right = [lifecycle(address, client) for address in addresses]
    assert left == right
    return count + 6
