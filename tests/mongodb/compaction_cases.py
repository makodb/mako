"""Compaction option order, live index coverage, and background configuration."""
from time import monotonic, sleep

from bson import BSON, Binary, Decimal128, Int64
from pymongo.errors import OperationFailure

from aggregation_replay import capture_commands, capture_pipeline, capture_wire, compare_pipeline
from replica_commands_cases import STRICT, envelopes, standalone
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import frame

DB = "compaction"
AUTO = "autoCompact"
COMPACT = "compact"
OFF = {AUTO: False, "$db": "admin"}
ON = {AUTO: True, "$db": "admin"}


def foreground():
    yield from envelopes([COMPACT], {COMPACT: ("missing", {})})
    yield "missing", [{"dropDatabase": 1}], {COMPACT: "c"}
    yield "empty", [{"create": "c"}], {COMPACT: "c"}
    yield "view", [{"create": "v", "viewOn": "c", "pipeline": []}], {COMPACT: "v"}
    yield "seeded", [
        {"insert": "c", "documents": [{"_id": n, "x": n, "tags": [n, n + 1]} for n in range(12)]},
        {"createIndexes": "c", "indexes": [{"key": {"x": 1}, "name": "x", "unique": True},
                                             {"key": {"tags": -1}, "name": "tags"}]},
    ], {COMPACT: "c", "dryRun": True}
    for i, value in enumerate(["", ".", ".foo", "$cmd", "missing", "v", "c", "x.y", "system.views",
                               "x" * 265, "a\0b", None, Int64(4), Binary(bytes(16), 4), Binary(bytes(4))]):
        for j, opts in enumerate([
            {}, {"force": True}, {"dryRun": True}, {"dryRun": True, "force": True},
            {"unknown": 1}, {"freeSpaceTargetMB": 0}, {"force": 1, "help": True},
            {"maxTimeMS": -1}, {"runOnce": False}, STRICT,
        ]):
            yield f"target-{i}-{j}", [], {COMPACT: value, **opts}
    values = [None, True, False, 1, 0, 2, -1, Int64(12), -0.5, 0.5, 1.5, Decimal128("0.51"), "", {}, []]
    for field in ["force", "dryRun", "freeSpaceTargetMB", "paddingFactor", "paddingBytes", "preservePadding"]:
        for i, value in enumerate(values):
            for j, extra in enumerate([{}, {"help": True}, {"writeConcern": {}}]):
                yield f"option-{field}-{i}-{j}", [], {COMPACT: "c", field: value, **extra}
    for i, value in enumerate([1, 20, 50, 100, Int64(2**31 + 5), Decimal128("2.9")]):
        for dry_run in [True, False]:
            yield f"threshold-{i}-{dry_run}", [], {COMPACT: "c", "freeSpaceTargetMB": value, "dryRun": dry_run}
    yield "after-delete", [{"delete": "c", "deletes": [{"q": {"x": {"$gte": 8}}, "limit": 0}]}], {COMPACT: "c"}
    yield "rebuilt", [{"reIndex": "c"}], {COMPACT: "c", "freeSpaceTargetMB": 1}
    yield "unique", [], {"insert": "c", "documents": [{"_id": 50, "x": 7}]}


def background():
    yield from envelopes([AUTO], {AUTO: (False, {})})
    for i, value in enumerate([False, True, None, 1, 0, "yes", [], {}]):
        for j, extra in enumerate([{}, {"help": True}, {"runOnce": True}, {"runOnce": 1}, {"force": False}, STRICT]):
            yield f"background-{i}-{j}", [OFF], {**OFF, AUTO: value, **extra}
    for field in ["runOnce", "freeSpaceTargetMB", "dryRun", "force", "unknown"]:
        for i, value in enumerate([None, True, False, -1, 0, 1, Int64(20), 1.5, Decimal128("0.5"), "", {}, []]):
            for j, extra in enumerate([{}, {"help": True}, {"writeConcern": {}}, {"maxTimeMS": -1}]):
                yield f"background-{field}-{i}-{j}", [OFF], {**OFF, field: value, **extra}
    for i, options in enumerate([{}, {"freeSpaceTargetMB": 1}, {"freeSpaceTargetMB": 20}, {"runOnce": False}]):
        for j, update in enumerate([{}, {"freeSpaceTargetMB": 1}, {"freeSpaceTargetMB": 20},
                                    {"runOnce": True}, {"runOnce": False}, {AUTO: False}]):
            yield f"configure-{i}-{j}", [OFF, {**ON, **options}], {**ON, **update}
    yield "disable", [], OFF
    yield "once", [], {**ON, "runOnce": True, "freeSpaceTargetMB": 1}
    yield "stop", [], OFF


def scans():
    for i, hint in enumerate(["_id_", "x", "tags", {"$natural": 1}]):
        for dry_run in [True, False]:
            yield f"scan-{i}-{dry_run}", {
                "find": "c", "filter": {}, "hint": hint, "batchSize": 2,
            }, [{COMPACT: "c", "dryRun": dry_run}]


def wire():
    for name, target, fields in [(COMPACT, "c", ["force", "dryRun"]), (AUTO, False, ["runOnce"])]:
        database = DB if name == COMPACT else "admin"
        for field in [name, *fields, "freeSpaceTargetMB", "help", "comment", "unknown"]:
            first = target if field == name else 1 if field == "freeSpaceTargetMB" else False
            for i, duplicate in enumerate([None, False, 1, "bad", {}, [], -1]):
                base = [(name, target)] if field == name else [(name, target), (field, first)]
                data = rawdoc([*base, (field, duplicate), ("$db", database)]).raw
                yield f"duplicate-{name}-{field}-{i}", frame(data, i % 2)
        for i, extra in enumerate([{}, {"help": True}, {"freeSpaceTargetMB": -1}, STRICT]):
            data = BSON.encode({name: target, **extra, "$db": database})
            yield f"sequence-{name}-{i}", frame(data, i % 2, sequence=("extra", [{}]))


def configure(db, request):
    # WiredTiger can still be stopping the preceding pass when we issue
    # the next setting. Retry only its transient ObjectIsBusy response.
    limit = monotonic() + 5
    while True:
        try:
            return db.command(request)
        except OperationFailure as error:
            if error.code != 314 or monotonic() >= limit:
                raise
            sleep(0.025)


def capture(address, client):
    standalone(address, client)
    try:
        records = capture_commands(address, client, DB, foreground())
        records += capture_commands(address, client, "admin", background(), send=configure)
        records += capture_pipeline(address, client, DB, [], scans())
        return records + capture_wire(address, wire())
    finally:
        with client(address) as conn:
            configure(conn.admin, {AUTO: False})
            conn.drop_database(DB)


def compaction_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
