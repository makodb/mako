"""Validate all-session selectors, cursor ownership and reuse."""
from concurrent.futures import ThreadPoolExecutor
from hashlib import sha256
from itertools import product
from bson import BSON, Binary, Int64

from bulk_write_cases import raw_command
from session_interrupt_cases import expensive_filter, wait_observed
from session_metadata_cases import a, b, uid

ALL = "killAllSessions"
PATTERN = "killAllSessionsByPattern"
USER = {"user": "alice", "db": "app"}
NAMED = Binary(sha256(b"alice@app").digest())
ID = {"id": a, "uid": uid}


def requests():
    for name in (ALL, PATTERN):
        for value in [None, False, 1, "a", {}, [], [None], [1], [{}], [{"unknown": None}], [None, None, 2]]:
            yield {name: value}
        for body, fields, db in product([[], None, [{}]], [
            {}, {"extra": 1}, {"help": True}, {"help": "x"}, {"maxTimeMS": -1},
            {"apiVersion": "1"}, {"apiVersion": "1", "apiStrict": True}, {"apiVersion": "2"},
            {"readConcern": {"level": "majority"}}, {"writeConcern": {"w": 1}}, {"lsid": {}},
            {"lsid": {"id": a}}, {"lsid": {"id": a}, "txnNumber": Int64(-1), "autocommit": True},
            {"txnNumber": Int64(5)}, {"lsid": {"id": a}, "autocommit": False},
        ], ["admin", "kill_probe"]):
            yield {name: body, **fields, "$db": db}
    for user in [USER, {}, {"user": "name"}, {"db": "app"}, {"user": 2, "db": "app"}, {"user": "a", "db": []},
                 {"user": None, "db": None}, {"user": "", "db": ""}, {**USER, "extra": 1}]:
        yield {ALL: [user]}
        yield {PATTERN: [{"users": [user]}]}
    for field in ["uid", "lsid", "users", "roles", "id", "extra"]:
        for value in [None, 2, "x", {}, [], Binary(bytes(31)), a, uid, [None], [1], [{}], [USER],
                      [{"db": "app", "role": "read"}]]:
            yield {PATTERN: [{field: value}]}
    for identity in [ID, {"id": a}, {"uid": uid}, {"id": a, "uid": None}, {"id": "bad", "uid": uid},
                     {"id": a, "uid": Binary(bytes(31))}, {**ID, "txnUUID": b}, {**ID, "txnNumber": Int64(1)},
                     {**ID, "txnUUID": b, "txnNumber": Int64(1)}, {**ID, "extra": 1}]:
        yield {PATTERN: [{"lsid": identity}]}


def capture(address):
    records = []
    for command in requests():
        db = command.pop("$db", "admin")
        reply = raw_command(address, db, command)
        records.append((BSON.encode({**command, "$db": db}), reply.raw))
    return records


def cursors(address):
    identities = [None, {"id": a}, {"id": b}, {"id": a, "uid": NAMED}, {"id": b, "uid": Binary(bytes(32))}]
    targets = [
        ({ALL: []}, {1, 2, 3, 4}), ({ALL: [USER]}, {3}), ({ALL: [{"user": "", "db": ""}]}, {1, 2}),
        ({PATTERN: []}, {1, 2, 3, 4}), ({PATTERN: [{}]}, {1, 2, 3, 4}),
        ({PATTERN: [{"uid": uid}]}, {1, 2}), ({PATTERN: [{"uid": NAMED}]}, {3}),
        ({PATTERN: [{"lsid": ID}]}, {1}), ({PATTERN: [{"lsid": ID}, {"uid": NAMED}]}, {1, 3}),
        ({PATTERN: [{"lsid": ID, "uid": NAMED}]}, {3}), ({PATTERN: [{"users": [USER]}]}, {1, 2, 3, 4}),
    ]

    def command(body):
        reply = raw_command(address, "kill_probe", body)
        assert reply["ok"], dict(reply)
        return reply

    command({"dropDatabase": 1})
    command({"insert": "rows", "documents": [{"_id": 1}]})
    count = 0
    try:
        for opening, (target, killed) in product([
            {"find": "rows", "batchSize": 0}, {"aggregate": "rows", "pipeline": [], "cursor": {"batchSize": 0}},
        ], targets):
            live = []
            for sid in identities:
                opts = {"lsid": sid} if sid else {}
                cursor = command({**opening, **opts})["cursor"]
                live.append((cursor["id"], opts))
            command({**target, "lsid": {"id": a}, "txnNumber": Int64(-1), "autocommit": True})
            for i, (cursor_id, opts) in enumerate(live):
                reply = raw_command(address, "kill_probe", {"getMore": cursor_id, "collection": "rows", **opts})
                if i in killed:
                    assert reply.get("code") == 43, (i, target, dict(reply))
                else:
                    assert reply["ok"] and list(reply["cursor"]["nextBatch"])[0]["_id"] == 1
                count += 1
            # A killed session can immediately start a fresh query.
            assert command({"find": "rows", "lsid": {"id": a}})["cursor"]["firstBatch"][0]["_id"] == 1
            count += 1
    finally:
        command({"dropDatabase": 1})
    return count


def interrupt(address):
    db = "kill_active"
    sid = {"id": a}
    count = 0
    try:
        rows = [{"_id": i, "work": 1_000_000} for i in range(30)]
        assert raw_command(address, db, {"insert": "rows", "documents": rows})["ok"]
        with ThreadPoolExecutor(max_workers=1) as executor:
            for target, pinned in product([{ALL: []}, {PATTERN: [{"lsid": ID}]}], [False, True]):
                query = {"find": "rows", "filter": expensive_filter(), "lsid": sid}
                cursor = None
                if pinned:
                    opened = raw_command(address, db, {**query, "batchSize": 0})
                    cursor = opened["cursor"]["id"]
                    assert cursor
                    query = {"getMore": cursor, "collection": "rows", "lsid": sid}
                pending = executor.submit(raw_command, address, db, query)
                wait_observed(address, pending, sid, cursor)
                assert raw_command(address, "admin", {PATTERN: [{"uid": NAMED}]})["ok"]
                assert not pending.done()
                assert raw_command(address, "admin", target)["ok"]
                reply = pending.result(timeout=30)
                assert reply.get("code") == 11601, dict(reply)
                if pinned:
                    assert raw_command(address, db, query).get("code") == 43
                assert raw_command(address, db, {"ping": 1, "lsid": sid})["ok"]
                count += 1
    finally:
        raw_command(address, db, {"dropDatabase": 1})
    return count


def kill_all_sessions(addresses, client):
    actual, reference = [capture(address) for address in addresses]
    differences = [(i, BSON(cmd).decode(), BSON(left).decode(), BSON(right).decode())
                   for i, ((cmd, left), (_, right)) in enumerate(zip(actual, reference, strict=True)) if left != right]
    assert not differences, (len(differences), differences[:4])
    left, right = [cursors(address) for address in addresses]
    assert left == right
    running, expected = [interrupt(address) for address in addresses]
    assert running == expected
    return len(reference) + left + running
