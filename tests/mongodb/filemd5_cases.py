"""Compare the legacy GridFS checksum command over ordered and malformed chunks."""
from bson import BSON, Binary, Decimal128, Int64, ObjectId
from pymongo.errors import OperationFailure

DB = "grid_checksums"
OBJECT = ObjectId("65aa0123456789abcdef0101")


def setup():
    chunks = [
        {"files_id": "gap", "n": 1, "data": b"x"},
        {"files_id": "duplicate", "n": 0, "data": b"x"},
        {"files_id": "duplicate", "n": 0, "data": b"y"},
        {"files_id": "missing", "n": 0},
        {"files_id": "text", "n": 0, "data": "invalid"},
        {"files_id": "null", "n": 0, "data": None},
        {"files_id": "skip", "n": -1, "data": b"ignored"},
        {"files_id": "skip", "n": "1", "data": b"ignored"},
        {"files_id": "skip", "n": Int64(0), "data": b"first"},
        {"files_id": "skip", "n": Int64(1), "data": Binary(b"second", 2)},
        {"files_id": "fraction", "n": 0.25, "data": b"first"},
    ]
    for file_id in ("file", 17, OBJECT, None, {"part": 2}, Binary(b"id")):
        for n, length in reversed(list(enumerate((1, 54, 8, 1, 56, 64, 127, 129)))):
            chunks.append({"files_id": file_id, "n": n,
                           "data": bytes((n + i * 11) % 256 for i in range(length))})
    yield {"dropDatabase": 1}
    yield {"insert": "fs.chunks", "documents": chunks}
    yield {"createIndexes": "fs.chunks", "indexes": [{"key": {"files_id": 1, "n": 1}, "name": "chunks"}]}
    yield {"create": "view.chunks", "viewOn": "fs.chunks", "pipeline": []}
    for root, index in [("plain", None), ("other", {"tag": 1}), ("by_file", {"files_id": 1}),
                        ("by_n", {"n": 1}), ("descending", {"files_id": -1, "n": -1}),
                        ("trailing", {"files_id": 1, "n": 1, "other": 1})]:
        name = root + ".chunks"
        yield {"insert": name, "documents": [{"files_id": "file", "n": n, "data": bytes([n])}
                                             for n in (4, 0, 2, 1, 3)]}
        if index:
            yield {"createIndexes": name, "indexes": [{"key": index, "name": root}]}


def commands():
    for file_id in ("file", 17, Int64(17), 17.0, Decimal128("17"), OBJECT, None, {"part": 2},
                    Binary(b"id"), "absent", "gap", "duplicate", "missing", "text", "null", "skip",
                    "fraction", [], False):
        yield {"filemd5": file_id}
    for root in ("fs", "", "absent", "plain", "by_file", "by_n", "descending", "trailing",
                 "other", "view", ".bad", "bad\x00root", "$dollar", 1, True, None, [], {}):
        yield {"filemd5": "file", "root": root}
    for options in ({"apiVersion": "1"}, {"apiVersion": "1", "apiStrict": True},
                    {"apiVersion": "1", "apiDeprecationErrors": True},
                    {"startAt": 2}, {"partialOk": False}, {"unknown": 1},
                    {"writeConcern": {"w": 1}}, {"writeConcern": {}},
                    {"help": True}, {"help": 1}, {"help": "x"}, {"help": True, "root": 1},
                    {"maxTimeMS": -1}, {"maxTimeMS": 0}, {"maxTimeMS": 1.2}, {"maxTimeMS": "x"},
                    {"readConcern": {}}, {"readConcern": True}, {"readConcern": {"level": "local"}},
                    {"readConcern": {"level": "majority"}}, {"readConcern": {"level": "snapshot"}}):
        yield {"filemd5": "file", **options}


def capture(address, client):
    rows = []
    with client(address) as connection:
        db = connection[DB]
        initial = list(setup())
        for command in initial:
            result = db.command(command)
            assert "writeErrors" not in result, result
        for command in commands():
            try:
                expected = db.command(command)
            except OperationFailure as error:
                expected = error.details
            rows.append({"setup": [{**item, "$db": DB} for item in initial] if not rows else [],
                         "command": {**command, "$db": DB}, "expected": expected})
    return rows


def filemd5_cases(addresses, client):
    actual, reference = [capture(address, client) for address in addresses]
    for left, right in zip(actual, reference, strict=True):
        assert BSON.encode(left["expected"]) == BSON.encode(right["expected"]), (left["command"], left["expected"], right["expected"])
    return len(reference)
