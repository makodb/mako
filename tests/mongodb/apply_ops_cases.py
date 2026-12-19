"""Standalone applyOps. Compare batch replies, write ordering and the resulting data."""
from datetime import datetime, timezone

from bson import BSON, Binary, Int64, Timestamp
from aggregation_replay import capture_commands, capture_pipeline, capture_wire, compare_pipeline
from replica_commands_cases import envelopes, standalone, STRICT
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import frame

DB = "apply_ops_tests"
NS = DB + ".c"
NOOP = {"op": "n", "ns": "", "o": {"msg": "test"}}
COMMAND = "applyOps"
BASE = {COMMAND: ([NOOP], {})}
FIRST = {"_id": 1, "a": 1, "b": 2, "nested": {"a": 1, "b": 2}, "ar": [1, 2, {"a": 5}]}


def batch(*operations, **options):
    return {COMMAND: list(operations), **options}


def insert(key, ns=NS, **fields):
    return {"op": "i", "ns": ns, "o": {"_id": key, **fields}}


def delete(key, ns=NS):
    return {"op": "d", "ns": ns, "o": {"_id": key}}


def update(key, change, ns=NS, **options):
    return {"op": "u", "ns": ns, "o": change, "o2": {"_id": key}, **options}


def ddl(spec, name=DB):
    return {"op": "c", "ns": name + ".$cmd", "o": spec}


def commands():
    yield from envelopes([COMMAND], BASE)
    for i, value in enumerate([1, None, True, "x", [], [[]], [None], [{}], [NOOP], [NOOP, {}]]):
        for j, extra in enumerate([{}, {"help": True}, STRICT, {"writeConcern": {"w": 2}}, {"maxTimeMS": -1}]):
            yield f"envelope-{i}-{j}", [], {COMMAND: value, **extra}
    for key in ["allowAtomic", "alwaysUpsert", "prepare", "partialTxn", "bypassDocumentValidation", "count",
                "ordered", "fromMigrate", "unknown"]:
        for i, value in enumerate([None, False, True, 1, Int64(1), -1.2, {}, [], "x"]):
            if value is not None:
                if key in ["alwaysUpsert", "prepare", "partialTxn"] and not isinstance(value, bool):
                    continue
                if key == "count" and type(value) not in (int, Int64, float):
                    continue
            yield f"option-{key}-{i}", [], batch(NOOP, **{key: value})
    for i, mode in enumerate(["InitialSync", "Secondary", "Recovering", "ApplyOps", "applyOps", "Recovery",
                              "", "x", None, 1, False, {}, []]):
        yield f"mode-{i}", [], batch(NOOP, oplogApplicationMode=mode)
    for i, entry in enumerate([
        0, "x", None, True, [], {}, {"other": 1}, {"op": None}, {"op": 1}, {"op": ""}, {"op": "n"},
        {"op": "n", "ns": ""}, {"op": "n", "ns": "x", "o": 1}, {"op": "n", "ns": None},
        {"op": "i", "ns": NS}, {"op": "i", "ns": 1, "o": {}}, {"op": "i", "ns": "", "o": {}},
        {"op": "c", "ns": NS}, {"op": "c", "ns": NS, "o": 1}, {"op": "c", "ns": NS, "o": {}},
        ddl({"ping": 1}), ddl({"unknown": "c"}), ddl({"insert": "c"}), ddl({"find": "c"}),
    ]):
        for j, before in enumerate([[], [NOOP], [NOOP, NOOP]]):
            yield f"entry-{i}-{j}", [], batch(*before, entry)
    for i, ns in enumerate(["", "x", "x.", "x..missing", ".missing", "x.y.z", "bad db.c",
                            DB + ".missing", NS + "\x00x", DB + ".$cmd"]):
        for kind in ["i", "u", "d", "n"]:
            yield f"namespace-{i}-{kind}", [], batch({"op": kind, "ns": ns, "o": {"_id": 1}})
    yield "seed", [{"create": "c"}, {"create": "v", "viewOn": "c"}], batch()
    for i, ns in enumerate([NS, DB + ".v", DB + ".absent"]):
        for j, entry in enumerate([insert(1, ns), delete(1, ns), update(1, {"$set": {"x": 2}}, ns)]):
            yield f"target-{i}-{j}", [], batch(entry)
    for i, op in enumerate(["i", "u", "d", "x", "db", "noop", "n"]):
        for j, payload in enumerate([None, {}, 2, False, [], [{"_id": 2}], {"a": 3}, {"_id": 1}]):
            yield f"shape-{i}-{j}", [], batch({"op": op, "ns": NS, "o": payload})
    for key, values in {
        "ts": [0, Timestamp(1, 1), None], "t": [1, 1.2, Int64(1), None], "h": [0, None], "v": [1, 2, 3],
        "wall": [1, datetime(2024, 2, 1, tzinfo=timezone.utc)], "b": [1, True, False, None],
        "ui": ["x", Binary(b"a"*16, 4), Binary(b"a"*16)], "fromMigrate": [1, True], "o2": [{}, 1, None],
        "stmtId": [1, [2], True], "checkExistenceForDiffInsert": [1, True], "lsid": [{}, 1],
        "txnNumber": [1, Int64(1)], "prevOpTime": [{}], "preImageOpTime": [{}], "postImageOpTime": [{}],
        "multiOpType": [1], "destinedRecipient": ["abc"], "upsert": [1], "needsRetryImage": [1], "other": [1],
    }.items():
        for i, value in enumerate(values):
            yield f"metadata-{key}-{i}", [], batch({**insert(1), key: value})
    yield "clear", [{"dropDatabase": 1}], batch()


def wire():
    for key in ["preCondition", "prepare", "partialTxn", "count", "alwaysUpsert", "allowAtomic",
                "bypassDocumentValidation", "oplogApplicationMode"]:
        for i, value in enumerate([None, False, True, 1, 0.5, "x", {}, [], [{}]]):
            yield f"raw-{key}-{i}", frame(BSON.encode(batch(NOOP, **{key: value}, **{"$db": DB})), i % 2)
    for i, fields in enumerate([
        [(COMMAND, 1)], [("alwaysUpsert", True), ("alwaysUpsert", False)],
        [("help", True), ("help", False)], [("comment", 1), ("comment", 2)],
        [("unknown", True), ("unknown", 1)], [("writeConcern", {}), ("writeConcern", {"w": 1})],
        [("readConcern", rawdoc([("level", "local"), ("level", "bad")]))],
    ]):
        command = rawdoc([(COMMAND, [NOOP]), *fields, ("$db", DB)]).raw
        for flags in [0, 1]:
            yield f"duplicate-{i}-{flags}", frame(command, flags)
    for i, extra in enumerate([{}, {"help": True}, STRICT, {"maxTimeMS": -1}]):
        command = BSON.encode({COMMAND: [], **extra, "$db": DB})
        yield f"sequence-{i}", frame(command, i % 2, sequence=("extra", [{}]))


def exercise():
    seed = [{"dropDatabase": 1}, {"create": "c"}]
    for i, command in enumerate([
        batch(insert(1, x=1, y=2)), batch(insert(1, x=3)), batch(NOOP, insert(2), insert(1, a=5), NOOP),
        batch(update(1, {"_id": 1, "z": 4})), batch(update(3, {"$set": {"x": 2}})),
        batch(update(3, {"$inc": {"x": 2}})), batch(update(1, {"$set": {"other": 1}}, b=True)),
        batch(delete(2), delete(2), delete(7)), batch(insert(7), delete(1), insert(1, y="last")),
        batch({**delete(7), "o": {"_id": 7, "nonmatching": 2}}),
        batch(insert(18), update(23, {"$set": {"x": 8}}), insert(19), alwaysUpsert=False),
        batch(update(25, {"$set": {"a": 3}}, b=True), alwaysUpsert=False),
        batch(update(99, {"$set": {"z": 2}}, b=False)), batch(update(99, {})),
        batch(insert(6, x=2), insert(6, x=1), insert(6, x=3)),
    ]):
        yield f"crud-{i}", seed if not i else [], command, ["c"]
    for i, invalid in enumerate([{}, 0, {"op": "i", "ns": "bad", "o": {}}, ddl({"ping": 1}),
                                 {"op": "bad", "ns": NS, "o": {}}, insert(4, DB + ".absent"),
                                 {**insert(1), "extra": 1}, update(1, {"unknown": 2})]):
        for j, opts in enumerate([{}, {"allowAtomic": False}, {"allowAtomic": True}]):
            yield f"partial-{i}-{j}", seed, batch(insert(101), NOOP, invalid, insert(102), **opts), ["c"]
    for i, opts in enumerate([{}, {"bypassDocumentValidation": False}, {"bypassDocumentValidation": True}]):
        setup = [{"dropDatabase": 1}, {"create": "c", "validator": {"x": {"$gt": 0}}}]
        yield f"validation-{i}", setup, batch(insert(1, x=-1), insert(2, x=4), **opts), ["c"]
    for i, change in enumerate([
        {"$v": 1, "$inc": {"a": 1}}, {"$v": 1, "$set": {"x": 4}}, {"$v": 0, "$set": {"x": 1}},
        {"$v": 2}, {"$v": 2, "diff": {}}, {"$v": 2, "diff": {"u": {"x": 2}}, "other": 1},
        {"x": 1, "_id": 1}, {"_id": 1, "n": 3}, {"_id": 9}, {}, {"x": 1},
    ]):
        setup = [*seed, {"insert": "c", "documents": [FIRST]}]
        yield f"replace-{i}", setup, batch(update(1, change)), ["c"]
    for i, delta in enumerate([
        {"d": {"b": False}, "u": {"a": 2}, "i": {"e": 1}}, {"i": {"a": 3, "f": 1}},
        {"u": {"f": 2, "k": 5}}, {"snested": {"d": {"a": False}, "i": {"p": 9}}},
        {"sar": {"a": True, "u1": 8, "s2": {"u": {"b": 7}}}}, {"sar": {"a": True, "l": 1}},
        {"sar": {"a": True, "u4": 9}}, {"smissing": {"u": {"a": 3}}}, {"sa": {"u": {"x": 6}}},
        {"sabsent": {"a": True, "u1": 2}}, {"i": {"new": 5}, "u": {"fixture": 10}},
        {"other": {}}, {"u": []}, {"sa": False},
    ]):
        setup = [*seed, {"insert": "c", "documents": [FIRST]}] if not i else []
        yield f"diff-{i}", setup, batch(update(1, {"$v": 2, "diff": delta})), ["c"]
    index = {"name": "x_1", "key": {"x": 1}, "v": 2}
    for i, command in enumerate([
        batch(ddl({"create": "c"})), batch(ddl({"create": "c"}), insert(1)),
        batch(ddl({"createIndexes": "c", **index})), batch(ddl({"dropIndexes": "c", "index": "x_1"})),
        batch(ddl({"create": "d"}), insert(2, DB + ".d")),
        batch(ddl({"applyOps": [insert(3), insert(4)]})),
        batch(ddl({"drop": "missing"})), batch(ddl({"collMod": "c", "validator": {"x": {"$gt": 1}}})),
        batch(insert(9), insert(10, x=2)), batch(ddl({"drop": "d"})),
        batch(ddl({"renameCollection": NS, "to": DB + ".d"}, "admin")),
        batch(ddl({"drop": "d"}), ddl({"drop": "c"})),
    ]):
        yield f"ddl-{i}", [{"dropDatabase": 1}] if not i else [], command, ["c", "d"]

    unique = [*seed, {"createIndexes": "c", "indexes": [{"name": "a_1", "key": {"a": 1}, "unique": True}]},
              {"insert": "c", "documents": [{"_id": 1, "a": 1}]}]
    for i, command in enumerate([
        batch(insert(2, a=1), insert(3, a=3)),
        batch(insert(2, a=2), insert(1, a=2), insert(4, a=4)),
        batch(insert(2, a=2), update(1, {"$set": {"a": 2}}), insert(7, a=7)),
        batch(insert(4, a=2), delete(4), insert(5, a=2)),
    ]):
        yield f"unique-{i}", unique, command, ["c"]
    for i, mode in enumerate(["ApplyOps", "Secondary", "Recovering", "InitialSync"]):
        for j, opts in enumerate([{}, {"alwaysUpsert": False}]):
            op = update(10, {"$set": {"v": 10}})
            yield f"mode-upsert-{i}-{j}", seed, batch(op, oplogApplicationMode=mode, **opts), ["c"]
    for i in [1, 5, 10, 11]:
        operation = insert(8)
        for _ in range(i):
            operation = ddl(batch(operation))
        yield f"nested-{i}", seed, batch(operation), ["c"]

    first = Binary(bytes.fromhex("0724877c87374dd2857e97424a9c7eab"), 4)
    second = Binary(bytes.fromhex("36a8b959c14b4aa28ac6ea1839992985"), 4)
    for i, op in enumerate([
        {**ddl({"create": "c"}), "ui": first},
        {**ddl({"create": "c"}), "ui": first},
        {**insert(1), "ui": first},
        {**update(1, {"$inc": {"x": 2}}), "ui": first},
        {**insert(2), "ui": second},
        {**delete(1), "ui": second},
        {**ddl({"create": "c"}), "ui": second},
        {**insert(3), "ui": second},
        {**ddl({"create": "d"}), "ui": first},
        {**insert(4, DB + ".d"), "ui": first},
        {**insert(5, DB + ".d"), "ui": second},
        {**ddl({"drop": "c"}), "ui": first},
        {**ddl({"drop": "c"}), "ui": second},
        {**ddl({"create": "c"}), "ui": Binary(b"e"*16, 4)},
    ]):
        yield f"uuid-{i}", [{"dropDatabase": 1}] if not i else [], batch(op), ["c", "d"]


def capture(address, client):
    standalone(address, client)
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            rows = capture_commands(address, client, DB, commands())
            for label, setup, command, collections in exercise():
                rows += capture_commands(address, client, DB, [(label, setup, command)])
                rows += capture_pipeline(address, client, DB, [], [
                    (label + "-rows-" + name, {"find": name, "sort": {"_id": 1}, "batchSize": 2}, [])
                    for name in collections
                ])
            rows.extend(capture_wire(address, wire()))
            return rows
        finally:
            conn.drop_database(DB)


def apply_ops_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
