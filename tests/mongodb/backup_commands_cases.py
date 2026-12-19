"""Backup locks, storage flushes, ordered fields and bounded writer waits."""
from concurrent.futures import ThreadPoolExecutor
from time import monotonic, sleep

from bson import BSON, Decimal128, Int64

from aggregation_replay import capture_commands, capture_pipeline, capture_wire, compare_pipeline
from replica_commands_cases import envelopes, standalone, STRICT
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import frame

DB = "backup_commands"
NAMES = ["fsync", "fsyncUnlock", "lockInfo"]
LOCK = {"fsync": 1, "lock": True, "$db": "admin"}
UNLOCK = {"fsyncUnlock": 1, "$db": "admin"}


def operations():
    yield from envelopes(NAMES)
    for name in NAMES:
        for field in ["async", "lock", "force", "allowFsyncFailure", "forBackup"]:
            for i, value in enumerate([True, False, None, 0, 1, -1, 0.5, Int64(0),
                                       Decimal128("0.1"), "", "no", {}, []]):
                yield f"{name}-{field}-{i}", [], {name: 1, field: value}
                if name == "fsync" and field == "lock":
                    yield f"release-{i}", [], UNLOCK
    for i, opts in enumerate([
        {"async": True}, {"async": False}, {"allowFsyncFailure": True}, {"comment": {"a": 3}},
        {"help": True}, {"writeConcern": {"w": 1}}, {"readConcern": {"level": "local"}},
        {"readConcern": {"level": "majority"}}, STRICT,
    ]):
        yield f"lock-options-{i}", [], {**LOCK, **opts}
        yield f"unlock-options-{i}", [], UNLOCK
    for i in range(4):
        yield f"lock-{i}", [], LOCK
    yield "flush-under-lock", [], {"fsync": 1}
    for i in range(5):
        yield f"unlock-{i}", [], UNLOCK


def writers():
    seed = [{"dropDatabase": 1}, {"insert": "c", "documents": [{"_id": 1, "n": 1}]}]
    yield "locked", seed, LOCK
    for name, request in [
        ("insert", {"insert": "c", "documents": [{"_id": 2}]}),
        ("update", {"update": "c", "updates": [{"q": {"_id": 1}, "u": {"$inc": {"n": 1}}}]}),
        ("delete", {"delete": "c", "deletes": [{"q": {"_id": 1}, "limit": 1}]}),
        ("modify", {"findAndModify": "c", "query": {"_id": 1}, "remove": True}),
        ("update-miss", {"update": "c", "updates": [{"q": {"_id": 9}, "u": {"$set": {"n": 3}}}]}),
        ("delete-miss", {"delete": "c", "deletes": [{"q": {"_id": 9}, "limit": 1}]}),
        ("modify-miss", {"findAndModify": "c", "query": {"_id": 9}, "remove": True}),
        ("update-absent", {"update": "missing", "updates": [{"q": {}, "u": {"$set": {"n": 3}}}]}),
        ("delete-absent", {"delete": "missing", "deletes": [{"q": {}, "limit": 1}]}),
        ("modify-absent", {"findAndModify": "missing", "remove": True}),
        ("compact", {"compact": "c", "dryRun": True}),
        ("validate", {"validate": "c"}),
        ("drop-index", {"dropIndexes": "c", "index": "n"}),
        ("drop-absent", {"drop": "other"}),
        ("collmod", {"collMod": "c", "validationLevel": "strict"}),
        ("bulk-write", {"bulkWrite": 1, "ops": [{"insert": 0, "document": {"_id": 9}}],
                        "nsInfo": [{"ns": DB + ".c"}], "$db": "admin"}),
        ("rename", {"renameCollection": DB + ".c", "to": DB + ".other", "$db": "admin"}),
        ("existing", {"create": "c"}),
        ("create", {"create": "other"}),
        ("indexes", {"createIndexes": "c", "indexes": [{"key": {"n": 1}, "name": "n"}]}),
        ("reindex", {"reIndex": "c"}),
        ("drop", {"drop": "c"}),
        ("drop-database", {"dropDatabase": 1}),
    ]:
        yield f"timeout-{name}", [], {**request, "maxTimeMS": 70}
    yield "read-locked", [], {"count": "c", "query": {"n": 1}, "maxTimeMS": 2000}
    yield "read-distinct", [], {"distinct": "c", "key": "n", "maxTimeMS": 2000}
    yield "released", [], UNLOCK
    yield "resumed", [], {"insert": "c", "documents": [{"_id": 2}], "maxTimeMS": 5000}
    for i, options in enumerate([
        {"insert": "c", "documents": [{"_id": 30}]},
        {"update": "c", "updates": [{"q": {"_id": 1}, "u": {"$set": {"n": 1}}}]},
        {"delete": "c", "deletes": [{"q": {"_id": 30}, "limit": 1}]},
        {"createIndexes": "c", "indexes": [{"key": {"n": 1}, "name": "n"}]},
        {"dropIndexes": "c", "index": "n"},
    ]):
        for j, value in enumerate([None, False, "bad", [], {}, -1, -0.5, 1.5, 2**31, Decimal128("-0.6"), 0, 5000]):
            yield f"deadline-{i}-{j}", [], {**options, "maxTimeMS": value}


def wire():
    for name in NAMES:
        for i, extra in enumerate([
            [(name, 2)], [("help", True), ("help", False)], [("comment", 1), ("comment", True)],
            [("async", 1), ("async", None)], [("unknown", True), ("unknown", False)],
            [("writeConcern", {}), ("writeConcern", {"w": 1})],
            [("readConcern", rawdoc([("level", "local"), ("level", "bad")]))],
        ]):
            data = rawdoc([(name, 1), *extra, ("$db", "admin")]).raw
            for flags in [0, 1]:
                yield f"raw-{name}-{i}-{flags}", frame(data, flags)
        for i, opts in enumerate([{}, {"help": True}, {"maxTimeMS": -1}, STRICT]):
            data = BSON.encode({name: 1, **opts, "$db": "admin"})
            yield f"sequence-{name}-{i}", frame(data, i % 2, sequence=("extra", [{}]))


def idle_sample(reply, resend):
    # On a shared reference process the background catalog cleanup or
    # checkpoint worker can hold locks between two otherwise identical
    # requests. Capture an actual idle response. Never filter a returned
    # row or repeat an operation with side effects.
    limit = monotonic() + 3
    while reply.get("lockInfo"):
        assert monotonic() < limit, reply
        sleep(0.02)
        reply = resend()
    return reply


def idle_command(db, command, reply):
    if "lockInfo" in command and reply.get("lockInfo"):
        request = {k: v for k, v in command.items() if k != "$db"}
        observed = idle_sample(reply, lambda: db.command(request))
        reply.clear()
        reply.update(observed)


def idle_wire(address):
    frames = list(wire())
    rows = capture_wire(address, frames)
    for i, frame in enumerate(frames):
        def sample():
            rows[i], = capture_wire(address, [frame])
            return rows[i]["expected"]["body"]

        if "lockInfo" in frame[0]:
            idle_sample(rows[i]["expected"]["body"], sample)
    return rows


def capture(address, client):
    standalone(address, client)
    try:
        records = capture_commands(address, client, "admin", operations(), idle_command)
        records += capture_commands(address, client, DB, writers())
        records += capture_pipeline(address, client, DB, [], [
            ("resumed-find", {"find": "c", "sort": {"_id": 1}}, []),
        ])
        return records + idle_wire(address)
    finally:
        with client(address) as conn:
            for _ in range(6):
                result = conn.admin.command({"fsyncUnlock": 1}, check=False)
                if not result.get("lockCount"):
                    break
            conn.drop_database(DB)


def waiting_writer(admin, tag):
    until = monotonic() + 8
    while monotonic() < until:
        current = admin.command({"currentOp": 1, "command.comment": tag, "waitingForLock": True})
        assert current.get("fsyncLock") is True, current
        if current["inprog"]:
            row, = current["inprog"]
            assert row["locks"]["Global"] == "w"
            assert row["lockStats"]["Global"]["acquireWaitCount"]["w"] >= 1
            rows = {r["resourceId"]: r for r in admin.command("lockInfo")["lockInfo"]}
            global_lock = rows["{1152921504606846978: Global, 2}"]
            owner, = [r for r in global_lock["granted"] if r["clientInfo"]["desc"] == "fsyncLockWorker"]
            assert owner["mode"] == "S" and owner["compatibleFirst"]
            match, = [r for r in global_lock["pending"] if r["clientInfo"].get("opid") == row["opid"]]
            assert match["mode"] == "IX"
            info = match["clientInfo"]
            assert info["connectionId"] == row["connectionId"] and info["client"] == row["client"]
            assert info["debugInfo"]["ns"] == f"{DB}.c"
            assert info["debugInfo"]["command"]["comment"] == tag
            return row["opid"]
        sleep(0.01)
    raise AssertionError(f"did not observe blocked writer for {tag}")


def waiters(address, client):
    # A separate control connection must remain available to release the lock
    # even if the writer is using the last socket in its own pool.
    with client(address) as control, client(address) as writer, ThreadPoolExecutor(max_workers=1) as pool:
        admin = control.admin
        control.drop_database(DB)
        control[DB].c.insert_one({"_id": 1})

        def submit(tag):
            return pool.submit(writer[DB].command, {
                "insert": "c", "documents": [{"_id": 2}], "comment": tag, "maxTimeMS": 15000,
            }, check=False)

        try:
            for depth in (1, 2):
                assert admin.command({"fsync": 1, "lock": True})["lockCount"] == depth
            interrupted = submit("interrupt")
            op = waiting_writer(admin, "interrupt")
            assert admin.command({"killOp": 1, "op": op})["ok"] == 1.0
            reply = interrupted.result(timeout=8)
            assert reply["code"] == 11601 and reply["ok"] == 0.0, reply
            resumed = submit("resume")
            op = waiting_writer(admin, "resume")
            assert admin.command("fsyncUnlock")["lockCount"] == 1
            assert waiting_writer(admin, "resume") == op
            assert not resumed.done()
            assert control[DB].c.count_documents({}, maxTimeMS=3000) == 1
            assert admin.command("fsyncUnlock")["lockCount"] == 0
            assert resumed.result(timeout=8)["n"] == 1
            assert not admin.command({"currentOp": 1, "command.comment": "resume"}).get("fsyncLock")
            assert control[DB].c.count_documents({}) == 2
        finally:
            for _ in range(2):
                if not admin.command("fsyncUnlock", check=False).get("lockCount"):
                    break
            control.drop_database(DB)


def backup_commands_cases(addresses, client):
    count = compare_pipeline(addresses, client, capture)
    for address in addresses:
        waiters(address, client)
    return count + 1
