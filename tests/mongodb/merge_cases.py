"""Exercise $merge string modes, update pipelines and partially successful writes."""
from itertools import product

from pymongo.errors import OperationFailure

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline

DB = "merge_probe"


def merge(spec):
    return {"$merge": spec}


def cases():
    for index, item in enumerate([
        None, 1, [], "", ".a", "bad$", "system.foo", {}, {"into": None}, {"into": 1},
        {"into": {}}, {"into": {"db": DB}}, {"into": {"coll": 1}}, {"into": {"coll": "sink", "x": 0}},
        {"into": "sink", "bad": 0}, {"into": {"db": "admin", "coll": "sink"}},
        *[{"into": "sink", "on": field} for field in ([], 1, ["a", 1], ["x", "x"], None, "k")],
        *[{"into": "sink", "whenMatched": v} for v in (1, None, "bad")],
        *[{"into": "sink", "whenNotMatched": v} for v in (1, "bad")],
        *[{"into": "sink", "let": v} for v in (1, {}, {"new": "$k"})],
    ]):
        yield f"invalid-{index}", aggregate([merge(item)]), []
    yield "placement", aggregate([merge("sink"), {"$limit": 1}]), []
    yield "duplicate", aggregate([merge("sink"), merge("sink")]), []
    yield "invalid-null", aggregate([{"$set": {"_id": None}}, merge("sink")]), []
    yield "invalid-array", aggregate([{"$set": {"_id": [1]}}, merge("sink")]), []
    for i, (matched, missing, batch) in enumerate(product(
        ["replace", "merge", "keepExisting", "fail"], ["insert", "discard", "fail"], [0, 1, 101],
    )):
        name = f"result{i}"
        spec = {"into": name, "whenMatched": matched, "whenNotMatched": missing}
        yield f"mode-{i}", aggregate([merge(spec)], batch), []
        yield f"state-{i}", aggregate([{"$sort": {"_id": 1}}], 1, name), []
    for i, options in enumerate([
        {}, {"on": "_id"}, {"on": ["_id"]}, {"whenNotMatched": None}, {"whenMatched": []},
        {"whenMatched": [{"$set": {"x": "$$new.k", "original": "$name"}}]},
        {"whenMatched": [{"$set": {"x": "$$v"}}], "let": {"v": {"$multiply": [2, "$k"]}}},
        {"whenMatched": [{"$replaceWith": "$$new"}]},
        {"whenMatched": [{"$set": {"x": "$$new.k"}}], "whenNotMatched": "discard"},
    ]):
        name = f"pipe{i}"
        spec = {"into": {"coll": name, "db": DB}, **options}
        yield f"pipeline-{i}", aggregate([merge(spec)], 1), []
        yield f"pipeline-state-{i}", aggregate([{"$sort": {"_id": 1}}], 1, name), []
    for i, opts in enumerate([{"apiVersion": "1", "apiStrict": True}, {"writeConcern": {"w": 1}},
                              {"allowDiskUse": False}, {"hint": "_id_"}]):
        yield f"option-{i}", aggregate([merge(f"new{i}")], 1, **opts), []
        yield f"option-state-{i}", aggregate([{"$sort": {"_id": 1}}], 1, f"new{i}"), []
    for batch in (0, 1):
        yield f"view-target-{batch}", aggregate([merge("view")], batch), []
        yield f"documents-{batch}", aggregate([{"$documents": [{"_id": 7, "v": "literal"}]}, merge("sink")], batch, 1), []
        yield f"literal-result-{batch}", aggregate([{"$sort": {"_id": 1}}], 1, "sink"), []
    yield "deferred", aggregate([merge("late")], 0), [
        {"insert": "late", "documents": [{"_id": 1, "preexisting": True}]},
        {"insert": "left", "documents": [{"_id": 5, "k": 4}]}]
    yield "after-deferred", aggregate([{"$sort": {"_id": 1}}], 1, "late"), []
    yield "self", aggregate([{"$match": {"_id": 1}}, {"$set": {"self": True}}, merge("left")]), []
    yield "after-self", aggregate([{"$sort": {"_id": 1}}]), []
    for i, value in enumerate([1, "$k", "$$ROOT"]):
        spec = {"into": "pipe0", "let": {"new": value}, "whenMatched": [{"$set": {"x": "$$new.k"}}]}
        yield f"new-{i}", aggregate([merge(spec)]), []
    for i, stages in enumerate([["bad"], [{"$set": {"x": "$$missing"}}], [{"$match": {}}],
                                 [{"$group": {"_id": 1}}], [{"$set": {"_id": 9}}], [{}], [{"$bad": 1}]]):
        for batch in (0, 1):
            spec = {"into": "pipe0", "whenMatched": stages}
            yield f"stages-{i}-{batch}", aggregate([merge(spec)], batch), []
        yield f"unmatched-{i}", aggregate([merge({**spec, "into": f"empty{i}"})]), []
        yield f"no-input-{i}", aggregate([{"$match": {"_id": 22}}, merge(spec)]), []
    for i, invalid in enumerate([None, [1]]):
        stage = {"$set": {"_id": {"$cond": [{"$eq": ["$_id", 2]}, invalid, 1]}}}
        yield f"bad-row-{i}", aggregate([{"$sort": {"_id": 1}}, stage, merge("invalid")]), []
        yield f"bad-state-{i}", aggregate([], 1, "invalid"), []
    for i, db in enumerate(["bad.db", "bad$", "a b", "", "bad/"]):
        yield f"namespace-{i}", aggregate([merge({"into": {"db": db, "coll": "ns"}})]), []


def capture(address, client):
    setup = [
        {"dropDatabase": 1},
        {"insert": "left", "documents": [{"_id": n, "k": n, "name": str(n)} for n in (1, 2, 3)]},
        {"create": "view", "viewOn": "left", "pipeline": []},
    ]
    for name in [*[f"result{i}" for i in range(36)], *[f"pipe{i}" for i in range(9)]]:
        setup.append({"insert": name, "documents": [{"_id": n, "name": "old", "old": True} for n in (1, 3)]})
    return capture_pipeline(address, client, DB, setup, cases())


def custom_keys(address, client):
    with client(address) as connection:
        db = connection[DB]
        incoming, sink = db.incoming, db.keysink
        incoming.insert_many([{"_id": key, "account": "a", "slot": key, "v": 2} for key in (1, 2)])
        spec = {"into": sink.name, "on": ["slot", "account"]}
        original = {"_id": 10, "account": "a", "slot": 1, "v": 1, "old": True}
        sink.insert_one(original)
        index = [("account", 1), ("slot", -1)]
        name = sink.create_index(index)

        def expect_error(prefix, code):
            try:
                list(incoming.aggregate([*prefix, merge(spec)]))
                raise AssertionError("expected a $merge failure")
            except OperationFailure as error:
                assert error.code == code, error.details

        expect_error([], 51183)
        sink.drop_index(name)
        sink.create_index(index, unique=True)
        for value, code in [(None, 51132), ([1], 51185)]:
            expect_error([{"$set": {"slot": value}}], code)
            assert list(sink.find()) == [original]
        expect_error([], 66)
        assert list(sink.find().sort("slot")) == [original, {"_id": 2, "account": "a", "slot": 2, "v": 2}]
        for mode in ("merge", "replace", "keepExisting"):
            sink.delete_many({})
            sink.insert_one(original)
            assert list(incoming.aggregate([{"$unset": "_id"}, merge({**spec, "whenMatched": mode})])) == []
            first, second = sink.find().sort("slot")
            expected = {**original, "v": 2}
            if mode == "replace":
                del expected["old"]
            assert first == (original if mode == "keepExisting" else expected)
            assert second.pop("_id") is not None
            assert second == {"account": "a", "slot": 2, "v": 2}


def merge_cases(addresses, client):
    count = compare_pipeline(addresses, client, capture)
    for address in addresses:
        custom_keys(address, client)
    return count + 7
