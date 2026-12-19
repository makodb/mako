"""Compare dbHash replies after checking host, timing and the local catalog UUIDs."""
from datetime import datetime
from hashlib import md5

from bson import BSON, Binary, Decimal128, Int64, ObjectId
from pymongo.errors import OperationFailure

DB = "dbhash_probe"
EMPTY = md5(b"").hexdigest()


def seed():
    yield {"create": "zz"}
    yield {"create": "empty"}
    yield {"insert": "abc", "documents": [
        {"_id": 4, "tail": 7, "a": "字"},
        {"_id": -1, "fraction": Decimal128("1.20"), "date": datetime(2002, 5, 17)},
        {"_id": 0, "nested": [{"b": 0.25}, 7], "t": True},
        {"_id": Int64(2**40), "data": Binary(bytes(range(256)), 128)},
    ]}
    yield {"insert": "dot.name", "documents": [
        {"_id": "z"}, {"_id": ObjectId("0123456789abcdef01234567")},
        {"_id": None}, {"_id": 1}, {"_id": {"k": 8}}, {"_id": False},
        {"_id": Binary(b"abc", 0)}, {"_id": "a"},
    ]}
    yield {"insert": "zz", "documents": [{"_id": i, "value": "v" * (i % 65)} for i in reversed(range(83))]}
    yield {"createIndexes": "abc", "indexes": [{"name": "other", "key": {"a": 1}}]}


def commands():
    for name in ("dbHash", "dbhash"):
        for value in (1, 0, -1, None, {}, [], False, "xyz", 1.25):
            yield {name: value}
        for value in (None, False, 0, "abc", {}, {"first": "abc"}, [], [""], ["not.found"],
                      ["empty"], ["dot.name"], ["zz", "abc", "zz"], ["empty", "missing"],
                      ["$dollar", "ab\x00c"], ["abc", None], [0], [False], [[]], [{}], [b"abc"]):
            yield {name: 1, "collections": value}
        for options in [
            {"ignored": 1}, {"skipTempCollections": True}, {"comment": {"note": "demo"}},
            {"help": True}, {"help": "bad"}, {"help": 0}, {"help": 1, "collections": [{}]},
            {"writeConcern": {"w": 1}}, {"collections": [1], "writeConcern": {"w": 1}},
            {"apiVersion": "2"}, {"apiVersion": "1", "apiStrict": True},
            {"apiVersion": "1", "apiStrict": False}, {"apiStrict": True},
            *[{"maxTimeMS": v} for v in (-1, "bad", 0, 5000, 0.25)],
            *[{"readConcern": v} for v in (1, {}, {"level": "local"}, {"level": "majority"},
                                           {"level": "available"}, {"level": "snapshot"},
                                           {"level": "linearizable"}, {"level": "bad"})],
        ]:
            yield {name: 1, **options}


def checked(db, command, catalog):
    try:
        reply = db.command(command)
    except OperationFailure as error:
        return {key: error.details[key] for key in ("ok", "errmsg", "code", "codeName")}
    return normalize(reply, catalog)


def normalize(reply, catalog):
    if "collections" in reply:
        assert list(reply) == ["host", "collections", "capped", "uuids", "md5", "timeMillis", "ok"]
        assert reply["host"] and ":" in reply["host"]
        assert type(reply["timeMillis"]) is int and reply["timeMillis"] >= 0
        assert list(reply["uuids"]) == list(reply["collections"])
        for name, uuid in reply["uuids"].items():
            assert uuid == catalog[name] and uuid.subtype == 4
        assert reply["md5"] == md5("".join(reply["collections"].values()).encode()).hexdigest()
        reply.update(host="<host>", timeMillis=0, uuids={name: True for name in reply["uuids"]})
    return reply


def capture(address, client):
    records = []
    with client(address) as connection:
        db = connection[DB]
        for changes, queries in [
            ([{"dropDatabase": 1}], [{"dbHash": 1}]),
            (list(seed()), commands()),
            ([{"update": "abc", "updates": [{"q": {"_id": 4}, "u": {"$set": {"x": 1}}}]}], [{"dbHash": 1}]),
            ([{"delete": "abc", "deletes": [{"q": {"_id": 0}, "limit": 1}]}], [{"dbHash": 1}]),
            ([{"drop": "zz"}], [{"dbhash": 1}]),
            ([{"create": "zz"}], [{"dbHash": 1}]),
            ([{"dropDatabase": 1}, {"create": "abc"}], [{"dbHash": 1}]),
        ]:
            for change in changes:
                result = db.command(change)
                assert "writeErrors" not in result, result
            catalog = {c["name"]: c["info"]["uuid"] for c in db.list_collections()}
            for query in queries:
                result = checked(db, query, catalog)
                records.append({"setup": [{**item, "$db": DB} for item in changes],
                                "command": {**query, "$db": DB}, "expected": result})
                changes = []
        assert records[0]["expected"]["md5"] == EMPTY
        assert records[-1]["expected"]["collections"] == {"abc": EMPTY}
        connection.drop_database(DB)
    return records


def catalog_changes(address, client):
    """A rename preserves the UUID and bytes. Only the physical view catalog is hashed."""
    with client(address) as connection:
        db = connection[DB]
        connection.drop_database(DB)
        db.source.insert_many([{"_id": i, "v": i % 7} for i in reversed(range(32))])

        def snapshot():
            catalog = {c["name"]: c["info"]["uuid"] for c in db.list_collections()
                       if c["type"] == "collection"}
            return checked(db, {"dbHash": 1}, catalog), catalog

        original, before = snapshot()
        db.source.rename("renamed")
        renamed, after = snapshot()
        assert before["source"] == after["renamed"]
        assert original["md5"] == renamed["md5"]
        db.command({"create": "positive", "viewOn": "renamed", "pipeline": [{"$match": {"v": {"$gt": 0}}}]})
        with_view, _ = snapshot()
        assert list(with_view["collections"]) == ["renamed", "system.views"]
        db.drop_collection("positive")
        dropped, _ = snapshot()
        assert dropped["collections"]["system.views"] == EMPTY
        db.renamed.drop()
        db.create_collection("renamed")
        recreated, final = snapshot()
        assert final["renamed"] != after["renamed"]
        connection.drop_database(DB)
        return [original, renamed, with_view, dropped, recreated]


def database_hash_cases(addresses, client):
    actual, reference = [capture(address, client) for address in addresses]
    for left, right in zip(actual, reference, strict=True):
        assert BSON.encode(left) == BSON.encode(right), (left, right)
    changes, expected = [catalog_changes(address, client) for address in addresses]
    for left, right in zip(changes, expected, strict=True):
        assert BSON.encode(left) == BSON.encode(right), (left, right)
    return len(actual) + len(changes)
