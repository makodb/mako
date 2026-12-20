"""Index-backed split points, validation phases and wire envelopes on 8.0."""
from itertools import product

from bson import BSON, Decimal128, Int64, MaxKey, MinKey

from aggregation_replay import capture_commands, capture_wire, compare_pipeline
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import frame

DB = "split_points_probe"
MB = 1 << 20
NAMES = ("splitVector", "checkShardingIndex", "autoSplitVector")


def request(name, collection="rows", key=None):
    key = {"v": 1} if key is None else key
    if name == "autoSplitVector":
        return {name: collection, "keyPattern": key, "min": {}, "max": {}, "maxChunkSizeBytes": MB}
    command = {name: DB + "." + collection, "keyPattern": key}
    if name == "splitVector":
        command["force"] = True
    return command


def setup():
    docs = [{"_id": i, "x": i % 4, "v": i // 2, "a": ["end", i], "s": i, "h": i,
             "k": {"nested": i}, "hidden": i, "filtered": i, "other": i} for i in range(21)]
    indexes = [
        ({"v": 1}, {}), ({"x": 1, "v": -1}, {}), ({"a": 1}, {}), ({"s": 1}, {"sparse": True}),
        ({"h": "hashed"}, {}), ({"k.nested": 1}, {}), ({"hidden": 1}, {"hidden": True}),
        ({"filtered": 1}, {"partialFilterExpression": {"filtered": {"$gt": 0}}}),
        ({"other": 1}, {"collation": {"locale": "en"}}),
    ]
    return [
        {"insert": "rows", "documents": docs},
        {"createIndexes": "rows", "indexes": [
            {"key": key, "name": "index_" + str(i), **options}
            for i, (key, options) in enumerate(indexes)]},
        {"create": "empty"},
        {"create": "view", "viewOn": "rows", "pipeline": []},
        {"create": "ordered", "clusteredIndex": {"key": {"_id": 1}, "unique": True}},
        {"insert": "ordered", "documents": [{"_id": i} for i in range(7)]},
    ]


def commands():
    yield "median", setup(), request("splitVector")
    for name in NAMES:
        base = request(name)
        yield name + "-missing", [], {name: base[name]}
        for i, target in enumerate([None, False, 1, [], {}, "", ".", "x", ".rows", "bad db.r", "a.b",
                                    DB + ".", DB + "..r", DB + ".$bad", DB + ".c\0d", DB + "." + "x"*270]):
            yield f"{name}-target-{i}", [], {**base, name: target}
        for collection, field in product(["view", "empty", "ordered", "absent"], ["_id", "v"]):
            yield f"{name}-{collection}-{field}", [], request(name, collection, {field: 1})
        for i, key in enumerate([None, 1, [], {}, "x", {"v": 1}, {"v": -1}, {"v": 0}, {"v": 1.0},
                                 {"v": True}, {"v": "hashed"}, {"k.nested": 1}, {"h": "hashed"},
                                 {"x": 1}, {"x": 1, "v": -1}, {"x": 1, "v": 1}, {"a": 1}, {"s": 1},
                                 {"hidden": 1}, {"filtered": 1}, {"other": 1}, {"missing": 1},
                                 {"_id": 1}, {"_id": -1}, {"_id": "hashed"}, {"_id": 1, "v": 1}]):
            yield f"{name}-index-{i}", [], {**base, "keyPattern": key}
        for i, extra in enumerate([
                {"unknown": 42}, {"help": True}, {"help": 1}, {"help": False}, {"help": "bad"},
                {"$db": "admin"}, {"maxTimeMS": -1}, {"maxTimeMS": 0}, {"comment": {"x": 1}},
                {"apiVersion": "1"}, {"apiVersion": "1", "apiStrict": True}, {"apiVersion": "2"},
                {"writeConcern": {"w": 1}}, {"readConcern": {"level": "majority"}},
                {"readConcern": {"level": "local"}}, {"readConcern": {"level": "snapshot"}},
                {"min": {"v": 1}}, {"max": {"v": 2}}, {"min": {"v": 2}, "max": {"v": 7}},
                {"min": {"v": 3}, "max": {"v": 3}}, {"min": {"v": 5}, "max": {"v": 2}},
                {"min": {"z": 1}, "max": {"z": 4}}, {"min": {"v": 1, "z": 0}, "max": {"v": 5}},
                {"min": 1, "max": 2}, {"min": None, "max": None}, {"min": {}, "max": {}},
                {"maxChunkSize": 1, "maxChunkSizeBytes": 0}, {"force": False, "maxChunkSize": 1},
                {"maxChunkObjects": 0, "maxChunkSize": 0},
        ]):
            yield f"{name}-options-{i}", [], {**base, **extra}
        for key in ["force", "limit", "maxChunkObjects", "maxChunkSizeBytes", "maxChunkSize", "maxSplitPoints"]:
            for i, value in enumerate([None, False, True, "x", [], {}, -1, 0, Decimal128("0.5"), 1.5,
                                       1, 2, 1024, 1025, MB-1, MB, 1024*MB, 1024*MB+1, Int64(1)]):
                yield f"{name}-{key}-{i}", [], {**base, key: value}

    for name in ["splitVector", "checkShardingIndex"]:
        for i, (start, end) in enumerate([(0, 1), (0, 2), (0, 3), (0, 4), (3, 9), (12, 17), (21, 35),
                                          (MinKey(), MaxKey())]):
            for field in ["_id", "v", "a", "x", "k.nested"]:
                yield f"{name}-range-{field}-{i}", [], {
                    **request(name, key={field: 1}), "min": {field: start}, "max": {field: end}}
    auto = request("autoSplitVector")
    for mask in range(16):
        yield "automatic-fields-" + str(mask), [], {
            k: v for i, (k, v) in enumerate(auto.items()) if not i or mask & (1 << (i-1))}


def wire_cases():
    for name in NAMES:
        base = {**request(name), "unknown": 5, "limit": 1}
        for key in base:
            data = rawdoc([*base.items(), (key, base[key]), ("$db", DB)]).raw
            yield f"{name}-dup-{key}", frame(data)
        for i, (before, flag, help_requested) in enumerate(product([True, False], [0, 1], [True, False])):
            data = BSON.encode({**base, "help": help_requested, "$db": DB})
            yield f"{name}-sequence-{i}", frame(data, flag, sequence=("extra", [{}]), before=before)


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            records = capture_commands(address, client, DB, commands())
            records.extend(capture_wire(address, wire_cases()))
            return records
        finally:
            conn.drop_database(DB)


def split_vector_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
