"""Tailable cursor behavior with live writers, deadlines and cancellation."""
from concurrent.futures import ThreadPoolExecutor
from time import monotonic
from uuid import UUID

from bson import Binary
from pymongo.cursor import CursorType

from bulk_write_cases import raw_command
from session_interrupt_cases import wait_observed

DB = "tailable_live"
NAME = "events"


def driver(db):
    checks = []
    for mode in [CursorType.TAILABLE, CursorType.TAILABLE_AWAIT]:
        db.drop_collection(NAME)
        c = db.create_collection(NAME, capped=True, size=16384, max=12)
        c.insert_many([{"_id": 90}, {"_id": 20}])
        with c.find({}, cursor_type=mode, batch_size=1) as cursor:
            if mode == CursorType.TAILABLE_AWAIT:
                cursor.max_await_time_ms(40)
            assert [next(cursor)["_id"], next(cursor)["_id"]] == [90, 20]
            original = cursor.cursor_id
            assert original and next(cursor, None) is None and cursor.alive
            c.insert_one({"_id": 10})
            assert next(cursor)["_id"] == 10 and cursor.cursor_id == original
            assert next(cursor, None) is None and cursor.alive
            checks.append(mode)
    return checks


def waits(db, address):
    checks = []

    def raw(command):
        return raw_command(address, DB, command)

    opened = raw({"find": NAME, "filter": {"_id": -1}, "tailable": True, "awaitData": True, "maxTimeMS": 250})
    cid = opened["cursor"]["id"]
    assert cid
    for extra, minimum in [({"maxTimeMS": 90}, .06), ({}, .75), ({"maxTimeMS": 0}, 0)]:
        start = monotonic()
        result = raw({"getMore": cid, "collection": NAME, **extra})
        elapsed = monotonic() - start
        assert elapsed >= minimum, (elapsed, extra)
        assert result["cursor"]["id"] == cid and not result["cursor"]["nextBatch"]
        checks.append("empty")
    raw({"killCursors": NAME, "cursors": [cid]})
    return checks


def concurrent(db, address, executor, action):
    def raw(command):
        return raw_command(address, DB, command)

    db.drop_collection(NAME)
    c = db.create_collection(NAME, capped=True, size=16384, max=4)
    c.insert_many([{"_id": i} for i in range(1, 5)])
    uuid = UUID(bytes=bytes(next(db.list_collections(filter={"name": NAME}))["info"]["uuid"]))
    sid = {"id": Binary(b"s" * 16, 4)}
    meta = {"lsid": sid} if action == "session" else {}
    opened = raw({"find": NAME, "tailable": True, "awaitData": True,
                  "filter": {"_id": {"$gt": 5}}, "batchSize": 5, **meta})
    cid = opened["cursor"]["id"]
    assert cid and not opened["cursor"]["firstBatch"]
    request = {"getMore": cid, "collection": NAME, "maxTimeMS": 4000, **meta}
    pending = executor.submit(raw, request)
    wait_observed(address, pending, cursor=cid)
    busy = raw(request)
    assert busy["code"] == 143 and str(cid) in busy["errmsg"], dict(busy)
    if action == "insert":
        c.insert_one({"_id": 5})
        assert not pending.done()
        c.insert_one({"_id": 7})
    elif action == "cursor":
        assert raw({"killCursors": NAME, "cursors": [cid]})["cursorsKilled"] == [cid]
    elif action == "session":
        assert raw({"killSessions": [sid]})["ok"]
    elif action == "drop":
        db.drop_collection(NAME)
    elif action == "rename":
        c.rename("moved", dropTarget=True)
    elif action == "rollover":
        c.delete_one({"_id": 4})
        c.insert_one({"_id": 6})
    result = pending.result(timeout=8)
    if action == "insert":
        assert result["cursor"]["id"] == cid
        assert [row["_id"] for row in result["cursor"]["nextBatch"]] == [7]
        assert raw({"killCursors": NAME, "cursors": [cid]})["cursorsKilled"] == [cid]
        return "new-row"
    expected = {"cursor": 237, "session": 11601, "drop": 175, "rename": 175, "rollover": 136}
    assert result.get("code") == expected[action], (action, dict(result))
    assert raw(request)["code"] == 43
    return result["code"], result["codeName"], result["errmsg"].replace(str(uuid), "<uuid>")


def tailable_runtime(addresses, client):
    expected = None
    for address in reversed(addresses):
        with client(address) as connection, ThreadPoolExecutor(max_workers=1) as executor:
            db = connection[DB]
            connection.drop_database(DB)
            try:
                results = driver(db) + waits(db, address)
                for action in ["insert", "cursor", "session", "rollover", "drop", "rename"]:
                    results.append(concurrent(db, address, executor, action))
            finally:
                connection.drop_database(DB)
        if expected is not None:
            assert results == expected, (results, expected)
        expected = results
    return len(expected)
