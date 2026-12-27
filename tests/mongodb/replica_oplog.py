"""Exercise native log records through the local.oplog.rs collection."""
from datetime import datetime
import time

from bson import Binary, Int64, Timestamp
from pymongo import CursorType

from retry_writes import send
from transactions import command, comparable


def check(conn, address, reopened=False):
    admin = conn.admin
    db = conn.logged
    oplog = conn.local["oplog.rs"]
    results = []
    info = next(conn.local.list_collections(filter={"name": "oplog.rs"}))
    assert info["options"]["size"] > 0 and info["options"]["capped"]
    assert not info["options"]["autoIndexId"] and "idIndex" not in info
    assert isinstance(info["info"]["uuid"], Binary)
    results.append(list(oplog.list_indexes()))
    if reopened:
        previous = oplog.find_one({"ns": "logged.rows", "op": "i", "o._id": 100})
        assert previous and previous["o"] == {"_id": 100}
        results.append(previous["o"])
        latest = oplog.find_one(sort=[("$natural", -1)])
        assert latest["ts"] >= previous["ts"]
        return results

    def note(**options):
        r = send(address, {"appendOplogNote": 1, **options, "$db": "admin"})
        results.append(comparable(r))
        return r

    anchor = admin.command("ping")["operationTime"]
    note()
    for value in (1, None, "x"):
        note(data=value)
    note(data={"point": 1})
    note(data={"point": 2}, maxClusterTime=anchor)
    note(data={"point": 3}, maxClusterTime=Timestamp(anchor.time + 120, 1))
    note(data={"point": 4}, maxClusterTime=False)
    note(data={"point": 5}, writeConcern={"w": 2})
    results.append([r["o"] for r in oplog.find({"op": "n", "o.point": {"$exists": True}})])
    assert results[-1] == [{"point": n} for n in (1, 3, 5)]

    coll = db.rows
    coll.insert_one({"_id": 1, "x": 0})
    coll.update_one({"_id": 1}, {"$inc": {"x": 1}, "$set": {"z": [10, 20, 30]}})
    coll.update_one({"_id": 1}, {"$unset": {"x": ""}, "$set": {"z.1": 4}})
    coll.replace_one({"_id": 1}, {"v": 5})
    coll.update_one({"_id": 1}, {"$set": {"v": 5}})
    coll.delete_one({"_id": 1})

    def row(entry):
        assert "_id" not in entry and isinstance(entry["ui"], Binary)
        return {key: entry[key] for key in ("op", "ns", "o", "o2") if key in entry}

    def entry(record):
        assert isinstance(record["t"], Int64) and record["t"] > 0 and record["v"] == 2
        assert isinstance(record["wall"], datetime)
        assert isinstance(record["ts"], Timestamp)
        return row(record)

    items = list(oplog.find({"ns": "logged.rows", "ts": {"$gt": anchor}}).batch_size(2))
    assert len(items) == 5 and len({r["ui"] for r in items}) == 1
    assert all(a["ts"] < b["ts"] for a, b in zip(items, items[1:]))
    results.extend(map(entry, items))
    results.append(entry(oplog.find_one({"ns": "logged.$cmd", "o.create": "rows"})))
    results.append(oplog.count_documents({"ns": "logged.rows", "op": "u"}))

    def run(n, q, **options):
        target = "admin" if ("commitTransaction" in q or "abortTransaction" in q) else "logged"
        request = command(n, q, sid=77, db=target, **options)
        response = send(address, request)
        assert response["ok"] == 1, response
        results.append(comparable(response))
        return request["lsid"]["id"]

    insert = {"insert": "rows", "documents": [{"_id": 7}]}
    session = run(1, insert, start=True)
    assert not oplog.find_one({"lsid.id": session})
    run(1, {"abortTransaction": 1})
    assert not oplog.find_one({"lsid.id": session})
    run(2, insert, start=True)
    run(2, {"update": "rows", "updates": [{"q": {"_id": 7}, "u": {"$set": {"n": 3}}}]})
    run(2, {"delete": "rows", "deletes": [{"q": {"_id": 7}, "limit": 1}]})
    for _ in range(2):
        run(2, {"commitTransaction": 1})
    record, = list(oplog.find({"lsid.id": session}))
    assert record["txnNumber"] == 2 and record["ns"] == "admin.$cmd"
    assert record["prevOpTime"]["t"] == -1
    results.append([row(item) for item in record["o"]["applyOps"]])
    assert len(results[-1]) == 3
    for _ in range(2):
        run(3, insert, transaction=False)
    retried, = list(oplog.find({"lsid.id": session, "txnNumber": 3}))
    assert retried["stmtId"] == 0
    results.append(entry(retried))

    def last_commit():
        sample = admin.command({"serverStatus": 1, "none": 1, "transactions": 1})
        last = sample["transactions"]["lastCommittedTransaction"]
        for field in ("operationCount", "oplogOperationBytes"):
            assert isinstance(last[field], Int64), last
        results.append(last)
        return last

    assert last_commit()["operationCount"] == 3
    for number, statement in enumerate([
        {"find": "rows", "filter": {"_id": 7}},
        {"insert": "rows", "documents": [{"_id": k, "a": [1, 4]} for k in (11, 12, 13)]},
        {"update": "rows", "updates": [{"q": {"_id": 11}, "u": {"$inc": {"a.1": 3}}}]},
        {"delete": "rows", "deletes": [{"q": {"_id": 13}, "limit": 1}]},
        {"create": "inTransaction"},
    ], 4):
        run(number, statement, start=True)
        run(number, {"commitTransaction": 1}, writeConcern={"w": 1, "j": True})
        report = last_commit()
        assert report["operationCount"] == (0 if number == 4 else 3 if number == 5 else 1)

    with oplog.find({"ns": "logged.rows"}, cursor_type=CursorType.TAILABLE_AWAIT,
                    no_cursor_timeout=False).max_await_time_ms(200) as tail:
        for _ in range(len(items) + 1):
            assert next(tail, None) is not None
        assert tail.alive
        coll.insert_one({"_id": 100})
        end = time.monotonic() + 5
        change = None
        while tail.alive and time.monotonic() < end:
            change = next(tail, None)
            if change is not None:
                break
        assert change["o"] == {"_id": 100}
        results.append(entry(change))
    return results


def ddl(conn):
    db = conn.logged_ddl
    start = conn.admin.command("ping")["operationTime"]
    db.create_collection("c", validator={"n": {"$gt": -1}})
    db.c.create_index("n", name="n1")
    db.c.insert_one({"_id": 1, "n": 0})
    db.c.create_index("x", name="x1")
    db.command("collMod", "c", validationLevel="off")
    db.command("collMod", "c", index={"name": "x1", "hidden": True})
    db.c.drop_indexes()
    db.c.rename("d")
    db.d.drop()
    db.create_collection("d")
    conn.drop_database(db.name)
    entries = list(conn.local["oplog.rs"].find({"ts": {"$gt": start}, "ns": db.name + ".$cmd"}))
    assert len(entries) == 13, entries
    assert entries[2]["o"]["indexBuildUUID"] == entries[3]["o"]["indexBuildUUID"]
    assert len({e["ui"] for e in entries[:10]}) == 1
    assert entries[9]["ui"] != entries[10]["ui"]
    results = []
    for event in entries:
        event["o"].pop("indexBuildUUID", None)
        prior = event.get("o2", {})
        if "collectionOptions_old" in prior:
            assert prior["collectionOptions_old"].pop("uuid") == event["ui"]
        results.append((event["o"], prior))
    return results


def differences(conn):
    coll = conn.logged.diff
    pad = "x" * 150
    obj = {"x": 1, "y": pad}
    large = {"b": obj, "a": [obj, {"x": 2, "y": pad}, True, 2, 3], "p": pad}
    small = {"b": {"x": 1}, "a": [1]}
    value = {"x": 9, "y": pad}
    rows = [
        (large, {"$set": {"a": [1, 2]}}),
        (large, {"$set": {"b": value}}),
        (large, {"$set": {"a.0": value}}),
        (large, {"$set": {"a.0.x": 9}}),
        (large, {"$set": {"a.7": 9}}),
        (large, {"$push": {"a": 9}}),
        (large, {"$push": {"a": {"$each": [9], "$position": 1}}}),
        (large, {"$pull": {"a": 3}}),
        (large, {"$pop": {"a": 1}}),
        (large, {"$pop": {"a": -1}}),
        (large, {"$addToSet": {"a": 4}}),
        (large, {"$inc": {"b.x": 1}}),
        (large, {"$unset": {"a.2": 1}}),
        (large, {"$rename": {"b.x": "b.q"}}),
        (large, [{"$set": {"b": value}}]),
        (large, [{"$set": {"x": {"k": 3}}}]),
        (large, [{"$set": {"a": [1]}}]),
        (large, {"$set": {"z.x": 3, "x.j": 5}}),
        (large, {"$unset": {"b.x": "", "a.1.x": ""}}),
        (small, {"$set": {"b": {"x": 9}}}),
        (small, {"$inc": {"b.x": 1}}),
        (small, [{"$set": {"b.x": 9}}]),
        (small, [{"$set": {"p": "q"}}]),
        (small, {"$push": {"a": None}}),
        (small, {"$set": {"a.5": 5}}),
        (small, {"$set": {"b.x": 2, "a.0": 9}}),
        ({"a": []}, {"$push": {"a": 2}}),
        ({"a": []}, {"$addToSet": {"a": 2}}),
        (small, {"$push": {"a": {"$each": [2], "$slice": 9}}}),
        (small, {"$push": {"a": {"$each": [2], "$sort": 1}}}),
        (small, {"$push": {"a": {"$each": [2], "$position": 1}}}),
        (small, {"$set": {"a.5.b": 2}}),
        (small, {"$set": {"a.5": None}}),
        (small, {"$set": {"a.5": 1, "a.7": None}}),
        ({"a": [{"x": 1}, {"x": 2}]}, {"$inc": {"a.$[].x": 1}}),
        ({"a": [{"x": 1}]}, {"$inc": {"a.$[].x": 1}}),
        ({"a": [1, 2, 3]}, {"$inc": {"a.$[]": 2}}),
        ({"a": [1, 2, 3]}, [{"$set": {"a": [1, 2]}}]),
        ({"a": [1, 2, 3], "z": pad}, [{"$set": {"a": [1, 2]}}]),
        ({"x": 1}, [{"$set": {"x": 2}}]),
        ({"x": 1}, [{"$set": {"x": "abc"}}]),
        ({"a": 1, "b": pad}, [{"$set": {"a": pad}}]),
        ({"a": 1, "b": 2}, [{"$set": {"a": pad}}]),
        ({"a": [{"x": 1}, {"x": 2}]}, {"$set": {"a.$[].x": 2}}),
    ]
    for n in (6, 7):
        rows.append(({"x": 1, "p": pad[:n]}, [{"$set": {"x": 2}}]))
    for i, (doc, mutation) in enumerate(rows):
        coll.insert_one({"_id": i, **doc})
        result = coll.update_one({"_id": i}, mutation)
        assert result.modified_count == 1, (i, result.raw_result)
    updates = list(conn.local["oplog.rs"].find({"ns": coll.full_name, "op": "u"}))
    assert len(updates) == len(rows)
    return [(r["o2"]["_id"], r["o"]) for r in updates]


def limits(conn, reopened=False):
    from bson import Decimal128
    from pymongo.errors import OperationFailure

    admin = conn.admin
    oplog = conn.local["oplog.rs"]
    results = []
    parsed = admin.command("getCmdLineOpts")["parsed"]
    results.append((parsed["replication"], parsed["storage"]["oplogMinRetentionHours"]))
    status = admin.command("serverStatus")
    assert "oplog" not in status and "oplogTruncation" in status
    assert "oplogTruncation" not in admin.command({"serverStatus": 1, "oplogTruncation": False})
    bounds = admin.command({"serverStatus": 1, "oplog": True, "none": 1})["oplog"]
    assert bounds["earliestOptime"] == oplog.find_one(sort=[("$natural", 1)])["ts"]
    assert bounds["earliestOptime"] <= bounds["latestOptime"]
    assert oplog.find_one({"ts": bounds["latestOptime"]})
    results.append(sorted(bounds))

    def options():
        stats = conn.local.command("collStats", "oplog.rs")
        item = oplog.options()
        assert stats["maxSize"] == item["size"]
        section = admin.command({"serverStatus": 1, "none": 1, "oplogTruncation": 1})["oplogTruncation"]
        results.append((item, sorted(section), section.get("oplogMinRetentionHours")))

    options()
    if reopened:
        assert oplog.options()["size"] == int(1024.75 * (1 << 20))
        assert status["oplogTruncation"]["oplogMinRetentionHours"] == 0.25
        return results

    assert oplog.options()["size"] == 1 << 20
    for value, opts in [
        (1, {}), (None, {}), ("x", {}), (False, {}), (1, {"size": None}),
        (1, {"size": 0}), (1, {"size": 989.999}), (1, {"size": 0.12345678}),
        (1, {"size": []}), (1, {"size": True}), (1, {"size": "1024"}),
        (1, {"minRetentionHours": "2"}), (1, {"minRetentionHours": -0.00001375}),
        (1, {"size": 1024, "minRetentionHours": -2}), (1, {"unknown": None}),
        (1, {"size": 1024, "extra": 1}), (1, {"size": 1024, "writeConcern": {"w": 1}}),
        (1, {"size": 990, "minRetentionHours": 2.5}), (42, {"size": Decimal128("990.123456789")}),
        (1, {"minRetentionHours": 0}), (1, {"size": Int64(1024), "comment": "resize"}),
        (1, {"size": 1024.75, "minRetentionHours": 2.0}),
    ]:
        try:
            results.append(admin.command({"replSetResizeOplog": value, **opts})["ok"])
        except OperationFailure as exc:
            results.append((exc.code, exc.details["codeName"], exc.details["errmsg"]))
        options()
    return results
