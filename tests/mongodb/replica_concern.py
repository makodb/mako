"""Write concern is checked after application, commit quorum before building."""
from datetime import datetime

from bson import Int64, Timestamp
from pymongo import WriteConcern
from pymongo.errors import WriteConcernError
from pymongo.read_concern import ReadConcern

from retry_writes import send
from transactions import command, comparable


def check(conn, address, reopened=False):
    results = []
    rows = conn.concern.rows

    def run(q, db="concern", **options):
        request = {**q, "$db": db, **options}
        reply = send(address, request)
        value = comparable(reply)
        if reply.get("ok") == 0 and reply.get("code") != 251:
            value = (value, reply.get("errmsg"), reply.get("writeConcernError"))
        results.append(value)
        return reply

    def insert(k):
        return {"insert": "rows", "documents": [{"_id": k}]}

    if reopened:
        assert rows.find_one({"_id": 401}) == {"_id": 401}
        for i, w in enumerate(["oneZone", "twoZones", {"region": 1}]):
            assert run(insert(i + 900), writeConcern={"w": w})["ok"]
        return results

    for i, concern in enumerate([
        {}, {"w": 1}, {"w": "majority", "wtimeout": 50}, {"w": 2},
        {"w": 5, "j": True}, {"w": 2, "fsync": True}, {"w": "neither", "wtimeout": 5},
        {"w": Int64(2), "wtimeout": -5}, {"w": 2.5, "j": False}, {"w": 2, "wtimeout": 2.8},
        {"w": 2, "wtimeout": "x"}, {"w": 2, "provenance": "implicitDefault"},
        {"w": "oneZone"}, {"w": "twoZones"}, {"w": {"region": 1}}, {"w": {"region": 2}},
        {"w": {"bad": 1}}, {"w": None}, {"w": ""}, {"w": -1}, {"w": 51}, {"w": {}},
        {"w": {"region": "x"}}, {"w": 2, "j": True, "fsync": True}, {"w": True},
    ]):
        reply = run(insert(i), writeConcern=concern)
        assert (rows.find_one({"_id": i}) is not None) == bool(reply["ok"]), (i, reply)
        if "writeConcernError" in reply:
            info = reply["writeConcernError"]["errInfo"]["writeConcern"]
            assert type(info["wtimeout"]) is int and not isinstance(info["w"], Int64)

    for q in [
        insert(1), {"update": "rows", "updates": [{"q": {"_id": 1}, "u": {"$inc": {"n": 1}}}]},
        {"delete": "rows", "deletes": [{"q": {"_id": 77}, "limit": 1}]},
        {"findAndModify": "rows", "query": {"_id": 1}, "update": {"$inc": {"n": 1}}, "new": True},
        {"create": "scratch"}, {"drop": "scratch"},
        {"aggregate": "rows", "pipeline": [{"$out": "copy"}], "cursor": {}},
        {"aggregate": "rows", "pipeline": [{"$merge": "copy"}], "cursor": {}},
        {"aggregate": "rows", "pipeline": [{"$match": {"_id": 1}}], "cursor": {}},
    ]:
        run(q, writeConcern={"w": 2})
    run(insert(71), "local", writeConcern={"w": 2})
    run({"bulkWrite": 1, "ops": [{"insert": 0, "document": {"_id": 90}}],
         "nsInfo": [{"ns": "concern.rows"}]}, "admin", writeConcern={"w": 2})

    def idx(coll, key):
        return {"createIndexes": coll, "indexes": [{"name": key, "key": {key: 1}}]}

    for j, quorum in enumerate([None, 0, 1, 2, "majority", "votingMembers", "unknown",
                                "oneZone", "twoZones", -1, 51, 1.5, "", True, {}]):
        key = "k" + str(j)
        q = idx("rows", key)
        if quorum is not None:
            q["commitQuorum"] = quorum
        reply = run(q)
        if reply["ok"]:
            run(q, writeConcern={"w": 2})
        else:
            assert key not in rows.index_information()
    run(idx("rows", "local"), "local")
    run(idx("rows", "local2"), "local", commitQuorum=1)
    assert run(idx("missing", "key"), commitQuorum=2)["code"] == 278
    assert "missing" not in conn.concern.list_collection_names()

    def numbered(n, q, **options):
        db = "admin" if "commitTransaction" in q or "abortTransaction" in q else "concern"
        return run(command(n, q, sid=75, db=db, **options), db)

    for wc in ({"w": 2}, {"w": 1}, {"w": "missing"}):
        numbered(1, insert(399), transaction=False, writeConcern=wc)
    for n, quorum in enumerate([0, 1, 2, "oneZone", "twoZones", "unknown"], 2):
        r = numbered(n, idx("t" + str(n), "n"), start=True, commitQuorum=quorum)
        if r["ok"]:
            numbered(n, {"abortTransaction": 1}, writeConcern={"w": 2})
    numbered(12, insert(401), start=True)
    for w in (2, "invalid", "majority"):
        numbered(12, {"commitTransaction": 1}, writeConcern={"w": w})
    assert rows.find_one({"_id": 401}) == {"_id": 401}
    missing = numbered(13, {"commitTransaction": 1}, writeConcern={"w": 2})
    assert missing["writeConcernError"]["code"] == 100
    try:
        rows.with_options(write_concern=WriteConcern(w=2)).insert_one({"_id": 515})
    except WriteConcernError as exc:
        results.append((exc.code, exc.details["codeName"]))
    else:
        raise AssertionError("impossible write concern acknowledged")
    results.append(rows.find_one({"_id": 515}))
    return results


def defaults(conn, address, reopened=False):
    admin = conn.admin
    results = []
    previous = None

    def inspect(reply):
        nonlocal previous
        if not reply.get("ok"):
            return {k: reply[k] for k in ("code", "codeName", "errmsg", "writeConcernError") if k in reply}
        value = comparable(reply)
        assert isinstance(value.pop("localUpdateWallClockTime"), datetime)
        if "updateOpTime" in value:
            timestamp = value.pop("updateOpTime")
            assert isinstance(timestamp, Timestamp)
            assert previous is None or previous <= timestamp
            previous = timestamp
            assert isinstance(value.pop("updateWallClockTime"), datetime)
        return value

    def current():
        query = {"getDefaultRWConcern": 1}
        local = inspect(admin.command({**query, "inMemory": True}))
        assert local.pop("inMemory") is True
        value = inspect(admin.command(query))
        assert local == value
        if previous is not None:
            settings = conn.config.settings.with_options(read_concern=ReadConcern("local"))
            row = settings.find_one({"_id": "ReadWriteConcernDefaults"})
            assert row["updateOpTime"] == previous, row
            assert isinstance(row["updateWallClockTime"], datetime)
            for key in ["defaultReadConcern", "defaultWriteConcern"]:
                if value[key + "Source"] == "global":
                    assert row[key] == value[key]
                else:
                    assert key not in row
        results.append(value)
        return value

    def change(read=None, write=None, **options):
        q = {"setDefaultRWConcern": 1, "$db": "admin", **options}
        if read is not None:
            q["defaultReadConcern"] = read
        if write is not None:
            q["defaultWriteConcern"] = write
        reply = send(address, q)
        results.append(inspect(reply))
        observed = current()
        if reply.get("ok"):
            assert results[-2] == observed
        return reply

    state = current()
    if reopened:
        assert state["defaultWriteConcern"]["w"] == 1 and state["defaultWriteConcernSource"] == "global"
        assert state["defaultReadConcern"] == {"level": "majority"}
        assert change(write={})["code"] == 20
        change(read={})
        return results
    for rc in [None, {}, {"level": "snapshot"}, {"level": "unknown"}, {"level": "linearizable"},
               {"level": "majority", "afterClusterTime": Timestamp(1, 1)},
               {"level": "local", "afterOpTime": {"ts": Timestamp(2, 1), "t": Int64(1)}},
               {"level": "majority", "provenance": "clientSupplied"}, {"level": "available"}]:
        change(read=rc)
    for i, rc in enumerate([None, {}, {"level": "local"}, {"level": "majority"}]):
        q = command(i + 1, {"find": "defaults"}, db="concern", sid=76, start=True)
        if rc is not None:
            q["readConcern"] = rc
        response = send(address, q)
        results.append(comparable(response))
        if response["ok"]:
            abort = command(i + 1, {"abortTransaction": 1}, db="admin", sid=76)
            assert send(address, abort)["ok"]
    change(read={})
    for wc in [{}, {"w": 0}, {"w": 0, "j": True}, {"wtimeout": 3}, {"j": True},
               {"w": "invalid"}, {"w": 1, "provenance": "clientSupplied"}, {"w": "oneZone"},
               {"w": 2, "j": True, "wtimeout": 55}]:
        change(write=wc)
    for i, wc in enumerate([None, {}, {"j": False}, {"wtimeout": 100}, {"wtimeout": 0},
                            {"fsync": True}, {"w": 2}, {"w": 1}, {"w": "majority"}]):
        q = {"insert": "defaults", "documents": [{"_id": i}], "$db": "concern"}
        if wc is not None:
            q["writeConcern"] = wc
        results.append(comparable(send(address, q)))
    assert conn.concern.defaults.count_documents({}) == 9
    for q in [command(10, {"insert": "defaults", "documents": [{"_id": 20}]},
                      sid=76, db="concern", start=True),
              command(10, {"commitTransaction": 1}, sid=76, db="admin")]:
        results.append(comparable(send(address, q)))
    failed = change({"level": "local"}, {"w": 1})
    assert failed["code"] == 100 and current()["defaultWriteConcern"]["w"] == 1
    assert change({"level": "majority"}, writeConcern={"w": 2})["code"] == 100
    change(write={})
    return results
