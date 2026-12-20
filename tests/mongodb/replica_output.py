"""Terminal aggregation and map-reduce stages executed on a secondary."""
from datetime import datetime
import re
import socket
from uuid import UUID

from retry_writes import message, send

READ = {"$readPreference": {"mode": "secondary"}}
ALL = {"writeConcern": {"w": 3, "wtimeout": 15000}}
SOURCE = [{"_id": 1, "n": 0}]
MODES = ("$out", "$merge", "replace", "merge", "reduce")


def result(reply):
    fields = {k: v for k, v in reply.items() if k not in ("$clusterTime", "operationTime", "topologyVersion")}
    if "errmsg" in fields:
        fields["errmsg"] = re.sub(r"tmp\.agg_out\.[0-9a-f-]{36}", "tmp.agg_out.UUID", fields["errmsg"])
    return fields


def output(mode, name, empty=False):
    where = {"missing": 0} if empty else {}
    if mode.startswith("$"):
        return {"aggregate": "rows", "pipeline": [{"$match": where}, {mode: name}], "cursor": {}}
    return {"mapReduce": "rows", "map": "function () { emit(this._id, 1); }",
            "reduce": "function (key, values) { return Array.sum(values); }",
            "query": where, "out": name if mode == "replace" else {mode: name}}


def issue(host, command, db="group"):
    return send(host, {**command, "$db": db})


def read(host, name, db="group"):
    return issue(host, {"find": name, "sort": {"_id": 1}, **READ}, db)["cursor"]["firstBatch"]


def concerns(primary, secondary):
    checks = []
    for index, mode in enumerate(MODES):
        target = f"output_{index}"
        q = output(mode, target)
        refused = issue(secondary, q)
        assert refused.get("code") == 13435 and not read(primary, target), refused
        checks.append(result(refused))
        for w in [1, "majority", 3, 0]:
            name = f"success_{len(checks)}"
            accepted = issue(secondary, {**output(mode, name), **READ, "writeConcern": {"w": w, "wtimeout": 15000}})
            assert accepted["ok"] and "writeConcernError" not in accepted, accepted
            checks.append((result(accepted), read(primary, name)))

        # An unsatisfiable concern can be a command error or a write concern
        # error. Compare the persisted data in addition to the reply.
        for host in [primary, secondary]:
            for w in [4, "missing"]:
                for empty in [False, True]:
                    name = f"wc_{len(checks)}"
                    setup = issue(primary, {"insert": name, "documents": [{"_id": -1}], **ALL})
                    assert setup.get("n") == 1 and not setup.get("writeConcernError"), setup
                    cmd = {**output(mode, name, empty), **READ, "writeConcern": {"w": w, "wtimeout": 800}}
                    reply = issue(host, cmd)
                    checks.append((result(reply), read(primary, name)))

    for host in [primary, secondary]:
        for stage in ["$out", "$merge"]:
            for w in [3, 4, "missing"]:
                name = f"deferred_{len(checks)}"
                q = {**output(stage, name), **READ, "cursor": {"batchSize": 0},
                     "writeConcern": {"w": w, "wtimeout": 10000}}
                opened = issue(host, q)
                cursor = opened["cursor"]
                assert cursor["id"] and cursor["firstBatch"] == [] and not read(primary, name), opened
                reply = issue(host, {"getMore": cursor["id"], "collection": "rows", **READ})
                checks.append((cursor["ns"], result(reply), read(primary, name)))
    return checks


def semantics(group, primary, secondary):
    checks = []

    def prepare(command):
        made = issue(primary, {**command, **ALL})
        assert made["ok"] and not made.get("writeErrors") and not made.get("writeConcernError"), made

    def publish(stage, name, before=(), db="group", extra=None):
        cmd = {"aggregate": "rows", "pipeline": [*before, stage], "cursor": {}, **READ, **ALL}
        reply = issue(secondary, {**cmd, **(extra or {})})
        checks.append((result(reply), read(primary, name, db)))
        return reply

    prepare({"insert": "sink", "documents": [{"_id": 1, "original": 3}]})
    merge = {"into": "sink", "let": {"k": {"$add": ["$n", 7]}, "now": "$stamp"},
             "whenMatched": [{"$set": {"v": {"$sum": ["$$k", "$$delta", "$original"]},
                                        "same": {"$eq": ["$$NOW", "$$now"]}}}]}
    publish({"$merge": merge}, "sink", [{"$set": {"stamp": "$$NOW"}}], extra={"let": {"delta": 8}})
    group.visible("sink", [{"_id": 1, "original": 3, "v": 18, "same": True}])
    for mode in ["fail", "keepExisting", "replace"]:
        publish({"$merge": {"into": "sink", "whenMatched": mode}}, "sink")
    publish({"$merge": {"into": "absent", "whenNotMatched": "fail"}}, "absent")
    publish({"$out": "duplicates"}, "duplicates", [{"$set": {"a": [1, 2]}}, {"$unwind": "$a"}])

    for stage in ["$merge", "$out"]:
        target = {"db": "away", "coll": stage[1:]}
        publish({stage: {"into": target} if stage == "$merge" else target}, target["coll"], db="away")
        name = "validation_" + stage[1:]
        prepare({"create": name, "validator": {"required": 1}})
        for bypass in [False, True]:
            publish({stage: name}, name, extra={"bypassDocumentValidation": bypass})

    ordering = {"locale": "en", "strength": 1}
    prepare({"insert": "collated_sink", "documents": [{"_id": "fixed", "u": "ABC"}]})
    prepare({"createIndexes": "collated_sink", "indexes": [
        {"name": "unique_u", "key": {"u": 1}, "unique": True, "collation": ordering}]})
    publish({"$merge": {"into": "collated_sink", "on": "u"}}, "collated_sink",
            [{"$project": {"u": {"$literal": "abc"}, "_id": 0, "n": 1}}], extra={"collation": ordering})

    series = {"db": "group", "coll": "output_events", "timeseries": {"timeField": "at"}}
    for day, target in enumerate([series, "output_events"], 1):
        when = datetime(2020, 3, day)
        reply = publish({"$out": target}, "output_events", [{"$set": {"at": when}}])
        assert reply["ok"], reply
        group.visible("output_events", [{"_id": 1, "n": 0, "at": when}])

    # Only the chosen secondary has these rows. Verify page boundaries
    # and that publication never re-runs the source on the primary.
    docs = [{"_id": i, "v": i * 3} for i in range(137)]
    inserted = issue(secondary, {"insert": "private_input", "documents": docs}, "local")
    assert inserted["n"] == len(docs), inserted
    assert not read(primary, "private_input", "local")
    reply = issue(secondary, {"aggregate": "private_input", "cursor": {}, **READ, **ALL,
                              "pipeline": [{"$out": {"db": "group", "coll": "copied"}}]}, "local")
    assert reply["ok"], reply
    group.visible("copied", docs)
    checks.append((result(reply), len(docs)))
    return checks


def paused(group, primary, secondary):
    checks = []
    for stage in ["$out", "$merge"]:
        name = "paused_" + stage[1:]
        lock = issue(secondary, {"fsync": 1, "lock": True}, "admin")
        assert lock.get("lockCount") == 1, lock
        try:
            reply = issue(secondary, {**output(stage, name), **READ, "maxTimeMS": 6000})
            assert reply["ok"] and read(primary, name) == SOURCE, reply
            at = reply["operationTime"]
            find = {"find": name, **READ}
            before = issue(secondary, find)
            assert before["cursor"]["firstBatch"] == [] and before["operationTime"] < at, before
            assert before["$clusterTime"]["clusterTime"] >= at, before
            wait = {**find, "readConcern": {"afterClusterTime": at}, "maxTimeMS": 200}
            blocked = issue(secondary, wait)
            assert blocked.get("code") == 50, blocked
        finally:
            unlocked = issue(secondary, {"fsyncUnlock": 1}, "admin")
            assert unlocked.get("lockCount") == 0, unlocked
        after = issue(secondary, {**wait, "maxTimeMS": 15000})
        assert after["cursor"]["firstBatch"] == SOURCE and after["operationTime"] >= at, after
        checks.append((result(reply), blocked["code"], result(after)))
    return checks


def stale_catalog(group, primary, secondary):
    checks = []

    def change(q, copies=2):
        r = issue(primary, {**q, "writeConcern": {"w": copies, "wtimeout": 15000}})
        assert r["ok"] and not r.get("writeErrors") and not r.get("writeConcernError"), r

    def seed(name, copies=2):
        change({"insert": name, "documents": [{"_id": "guard", "value": 0}]}, copies)

    names = ["fresh_sink", "removed_sink", "recreated_sink", "altered_sink"]
    for name in names[1:]:
        seed(name, 3)
        group.visible(name, [{"_id": "guard", "value": 0}])
    lock = issue(secondary, {"fsync": 1, "lock": True}, "admin")
    assert lock.get("lockCount") == 1, lock
    try:
        seed(names[0])
        change({"drop": names[1]})
        change({"drop": names[2]})
        seed(names[2])
        change({"collMod": names[3], "validator": {"value": 0}})
        for name in names:
            cmd = {**output("$out", name), **READ, "maxTimeMS": 10000}
            reply = result(issue(secondary, cmd))
            if name == names[2]:
                assert reply["ok"] and read(primary, name) == SOURCE, reply
            else:
                assert reply.get("code") == 125, reply
            if name == names[3]:
                info = issue(primary, {"listCollections": 1, "filter": {"name": name}})
                uuid = UUID(bytes=info["cursor"]["firstBatch"][0]["info"]["uuid"])
                assert str(uuid) in reply["errmsg"], reply
                reply["errmsg"] = reply["errmsg"].replace(str(uuid), "<target UUID>")
            checks.append((reply, read(primary, name)))
    finally:
        unlock = issue(secondary, {"fsyncUnlock": 1}, "admin")
        assert unlock.get("lockCount") == 0, unlock
    group.visible(names[2], SOURCE)
    return checks


def cancel(group, primary, secondary, poll):
    # MongoDB 8.0.38 can block beyond maxTimeMS here. Check our cancellation
    # boundary independently, without a long-running reference request.
    name = "cancelled"
    rows = [{"_id": -1}]
    made = issue(primary, {"insert": name, "documents": rows, **ALL})
    assert made.get("n") == 1 and not made.get("writeConcernError"), made
    locked = issue(primary, {"fsync": 1, "lock": True}, "admin")
    assert locked.get("lockCount") == 1, locked
    try:
        for stage in ["$out", "$merge"]:
            cmd = {**output(stage, name), **READ, "comment": "blocked output"}
            expired = issue(secondary, {**cmd, "maxTimeMS": 200})
            assert expired.get("code") == 50, expired

            def pending():
                return issue(secondary, {"currentOp": 1, "command.comment": "blocked output"}, "admin")["inprog"]

            host, port = secondary.rsplit(":", 1)
            for kill in (False, True):
                with socket.create_connection((host, int(port)), timeout=6) as stream:
                    stream.sendall(message({**cmd, "$db": "group", "maxTimeMS": 10000}))
                    active, = poll(pending, timeout=5)
                    if kill:
                        killed = issue(secondary, {"killOp": 1, "op": active["opid"]}, "admin")
                        assert killed["ok"], killed
                        assert stream.recv(16)
                poll(lambda: not pending(), timeout=5)
    finally:
        unlocked = issue(primary, {"fsyncUnlock": 1}, "admin")
        assert unlocked.get("lockCount") == 0, unlocked
    group.visible(name, rows)


def run(group, leader, poll):
    primary = group.hosts[leader]
    secondary = group.hosts[(leader + 1) % len(group.hosts)]
    checks = concerns(primary, secondary)
    checks += semantics(group, primary, secondary)
    checks += paused(group, primary, secondary)
    checks += stale_catalog(group, primary, secondary)
    if group.binary:
        cancel(group, primary, secondary, poll)
    return checks
