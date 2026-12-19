"""Conversion and cloning retain a suffix in original insertion order."""
from bson import BSON, Binary, Decimal128, Int64
from aggregation_replay import aggregate, capture_commands, capture_pipeline, capture_wire, compare_pipeline
from replica_commands_cases import envelopes, standalone, STRICT
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import frame

DB = "capped_copy_tests"
CLONE, CONVERT = "cloneCollectionAsCapped", "convertToCapped"
BASE = {CLONE: ("missing", {"toCollection": "d", "size": 32}), CONVERT: ("missing", {"size": 32})}
INSERT = [100, -91, 13, 65, 9, -9, 21, -2, 2, 55, 127, 11, -1, 3]
DOCS = [{"_id": value, "i": i, "pad": "a" * ((i * 37 + 5) % 84)} for i, value in enumerate(INSERT)]


def commands():
    yield from envelopes([CLONE, CONVERT], BASE)
    names = [None, True, 2, {}, [], Binary(b"a" * 16, 4), "missing", ".bad", "$bad", "", "a.b", "x\0y"]
    for name, (_, base) in BASE.items():
        for i, source in enumerate(names):
            for j, opts in enumerate([{}, {"help": True}, {"unknown": 1}, {"maxTimeMS": -1},
                                      {"size": None}, {"writeConcern": {"w": 2}}, STRICT]):
                yield f"source-{name}-{i}-{j}", [], {name: source, **base, **opts}
        for i, value in enumerate([None, False, True, {}, [], "x", 0, -1, 0.9, 1.0, 1.5, 80, Int64(2**50),
                                   Int64(2**50+1), Decimal128("0.6")]):
            for j, extra in enumerate([{}, {"help": True}, {"temp": True}, {"max": 2}]):
                yield f"size-{name}-{i}-{j}", [], {name: "missing", **base, "size": value, **extra}
    for i, dest in enumerate(names):
        yield f"to-{i}", [], {CLONE: "missing", "toCollection": dest, "size": 16}
    yield "seed", [{"insert": "c", "documents": DOCS}, {"create": "v", "viewOn": "c"}], {"count": "c"}
    for source in ["v", "c", "missing", "system.absent"]:
        for i, dest in enumerate([*names, "c", "v", "out", "system.unknown"]):
            op = {CLONE: source, "toCollection": dest, "size": 80}
            yield f"copy-{source}-{i}", [{"drop": "out"}], op
        if source != "c":
            yield f"convert-{source}", [], {CONVERT: source, "size": 80}
    for i, value in enumerate([None, False, True, "true", 0, 1, {}, []]):
        yield f"temp-{i}", [{"drop": "d"}], {CLONE: "c", "size": 64, "toCollection": "d", "temp": value}
    yield "after", [{"dropDatabase": 1}], {"count": "c"}


def reads(label, target):
    for i, opts in enumerate([{}, {"sort": {"$natural": -1}}, {"sort": {"_id": 1}},
                              {"hint": "_id_"}, {"filter": {"_id": {"$gt": 0}}, "sort": {"_id": -1}}]):
        yield f"{label}-read-{i}", {"find": target, "batchSize": 2, **opts}, []
    yield f"{label}-stats", aggregate([
        {"$collStats": {"storageStats": {}}},
        {"$project": {"_id": 0, "size": "$storageStats.size", "count": "$storageStats.count",
                      "max": "$storageStats.max", "maxSize": "$storageStats.maxSize",
                      "capped": "$storageStats.capped", "nindexes": "$storageStats.nindexes"}},
    ], source=target), []


def copies(address, client):
    for j, opts in enumerate([{}, {"capped": True, "size": 1024, "max": 6},
                              {"validator": {"i": {"$gte": 0}}, "validationLevel": "strict"}]):
        for i, size in enumerate([1, 34, 102, 180, 300, 519, 1024, 4096]):
            label = f"rows-{j}-{i}"
            setup = [{"dropDatabase": 1}, {"create": "c", **opts},
                     {"createIndexes": "c", "indexes": [{"key": {"i": 1}, "name": "i_1", "unique": True}]},
                     {"insert": "c", "documents": DOCS},
                     {"update": "c", "updates": [{"q": {"_id": 55}, "u": {"$set": {"extra": "abc"}}}]},
                     {CLONE: "c", "toCollection": "d", "size": size}]
            yield from capture_pipeline(address, client, DB, setup, reads(label + "-clone", "d"))
            yield from capture_pipeline(address, client, DB, [{CONVERT: "c", "size": size}],
                                        reads(label + "-converted", "c"))
            new = [{"_id": 204, "i": 204}, {"_id": -800, "i": 901}]
            for target in ["c", "d"]:
                yield from capture_pipeline(address, client, DB, [{"insert": target, "documents": new}],
                                            reads(label + "-appended-" + target, target))


def wire():
    for name, (source, base) in BASE.items():
        for i, fields in enumerate([
            [(name, 1)], [("size", None)], [("size", 0)], [("toCollection", "other")],
            [("help", True), ("help", False)], [("comment", 1), ("comment", 2)],
            [("unknown", True), ("unknown", 1)],
            [("writeConcern", {}), ("writeConcern", {"w": 1})],
            [("readConcern", rawdoc([("level", "local"), ("level", "bad")]))],
        ]):
            command = rawdoc([(name, source), *base.items(), *fields, ("$db", DB)]).raw
            for flags in [0, 1]:
                yield f"raw-{name}-{i}-{flags}", frame(command, flags)
        for i, extra in enumerate([{}, {"help": True}, STRICT, {"maxTimeMS": -1}]):
            command = BSON.encode({name: source, **base, **extra, "$db": DB})
            yield f"sequence-{name}-{i}", frame(command, i % 2, sequence=("extra", [{}]))


def capture(address, client):
    standalone(address, client)
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            rows = capture_commands(address, client, DB, commands())
            rows.extend(copies(address, client))
            rows.extend(capture_wire(address, wire()))
            return rows
        finally:
            conn.drop_database(DB)


def capped_conversion_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
