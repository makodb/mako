"""Real single-member elections, role admission and cursor continuity."""
import re
import time

from bson import Timestamp
from pymongo import MongoClient, ReadPreference

from retry_writes import send
from transactions import command, comparable


def transitions(address, name):
    results = []
    db = "role_test"
    rows = [{"_id": n} for n in range(3)]
    preference = {"$readPreference": {"mode": "secondaryPreferred"}}

    def raw(q, database="admin"):
        return send(address, {**q, "$db": database})

    def compare(q, database="admin"):
        r = raw(q, database)
        # A zero catch-up period also gives the reference zero time to
        # obtain its global lock. Retry only a rejected lock acquisition.
        if "replSetStepDown" in q:
            for _ in range(4):
                if r.get("code") != 24:
                    break
                time.sleep(0.05)
                r = raw(q, database)
        if r.get("ok"):
            results.append(comparable(r))
        else:
            msg = re.sub(r"as of [0-9T:.+-]+\.", "as of <time>.", r["errmsg"])
            results.append((comparable(r), msg.replace(address, "<host>"), "topologyVersion" in r))
        return r

    def role(expected):
        deadline = time.monotonic() + 10
        while True:
            h = raw({"hello": 1})
            status = raw({"replSetGetStatus": 1})
            if (status.get("myState") == expected and h.get("isWritablePrimary") == (expected == 1)
                    and h.get("secondary") == (expected == 2)):
                break
            assert time.monotonic() < deadline, (h, status)
            time.sleep(0.025)
        assert h["me"] == address and h["hosts"] == [address]
        assert ("primary" in h) == ("electionId" in h) == (expected == 1)
        member, = status["members"]
        assert member["state"] == expected
        assert status["term"] == raw({"replSetGetConfig": 1})["config"]["term"]
        results.append((sorted(h), sorted(status), sorted(member), member["stateStr"], member.get("maintenanceMode")))
        return h, status

    start, initial = role(1)
    for q in [
        {"replSetAbortPrimaryCatchUp": 1},
        {"replSetStepDown": -1}, {"replSetStepDown": 1},
        {"replSetStepDown": 1, "force": True, "secondaryCatchUpPeriodSecs": 2},
        {"replSetStepDown": 15, "secondaryCatchUpPeriodSecs": -1},
        {"replSetStepDown": 15, "secondaryCatchUpPeriodSecs": 1.9},
        {"replSetStepDown": 15, "secondaryCatchUpPeriodSecs": None},
        {"replSetStepDown": 15, "secondaryCatchUpPeriodSecs": False},
        {"replSetStepDown": 15, "secondaryCatchUpPeriodSecs": "bad"},
        {"replSetStepDown": 15, "secondaryCatchUpPeriodSecs": 0},
        {"replSetStepDown": 15, "secondaryCatchUpPeriodSecs": 1, "maxTimeMS": 150},
    ]:
        compare(q)
    assert raw({"hello": 1})["isWritablePrimary"]
    assert raw({"insert": "rows", "documents": rows}, db)["n"] == 3
    first = raw({"find": "rows", "batchSize": 1}, db)["cursor"]
    watch = raw({"aggregate": "rows", "pipeline": [{"$changeStream": {}}], "cursor": {}}, db)["cursor"]
    started = command(301, {"insert": "rows", "documents": [{"_id": 4}]}, sid=701, db=db, start=True)
    assert send(address, started)["n"] == 1
    compare({"replSetStepDown": 60, "force": True})
    paused, secondary = role(2)
    assert paused["topologyVersion"]["counter"] > start["topologyVersion"]["counter"]
    assert secondary["term"] == initial["term"]
    compare({"getMore": first["id"], "collection": "rows"}, db)
    continued = raw({"getMore": watch["id"], "collection": "rows", "maxTimeMS": 40}, db)
    assert continued["cursor"]["id"] == watch["id"] and not continued["cursor"]["nextBatch"]
    results.append(sorted(continued["cursor"]))

    for q in [
        {"find": "rows"}, {"aggregate": "rows", "pipeline": [{"$changeStream": {}}], "cursor": {}},
        {"count": "rows"}, {"distinct": "rows", "key": "_id"}, {"listIndexes": "rows"},
        {"listCollections": 1}, {"explain": {"find": "rows"}},
        {"insert": "rows", "documents": [{"_id": 5}]}, {"create": "no"},
        {"update": "rows", "updates": [{"q": {}, "u": {"$inc": {"x": 1}}}]},
        {"drop": "rows"}, {"delete": "rows", "deletes": [{"q": {}, "limit": 0}]},
        {"aggregate": "rows", "pipeline": [{"$out": "absent"}], "cursor": {}, **preference},
    ]:
        compare(q, db)
    for mode in ["primary", "secondary", "secondaryPreferred", "primaryPreferred", "nearest"]:
        compare({"find": "rows", "$readPreference": {"mode": mode}}, db)
    with MongoClient(address, replicaSet=name, read_preference=ReadPreference.SECONDARY,
                     serverSelectionTimeoutMS=8000, socketTimeoutMS=10000) as reader:
        assert list(reader[db].rows.find().sort("_id")) == rows
        results.append(reader[db].rows.count_documents({}))

    for q in [command(301, {"commitTransaction": 1}, sid=701, db="admin"),
              command(301, {"abortTransaction": 1}, sid=701, db="admin"),
              command(302, {"find": "rows"}, start=True, sid=702, db=db),
              command(303, {"insert": "rows", "documents": [{"_id": 7}]}, transaction=False,
                      sid=703, db=db)]:
        r = compare(q, q["$db"])
        assert r.get("code") == 10107 and r.get("errorLabels")

    local = raw({"insert": "role_local", "documents": [{"_id": 4}]}, "local")
    assert local["opTime"] == Timestamp(0, 0)
    compare({"find": "role_local"}, "local")
    for q in [
        {"replSetStepDown": 60, "force": True}, {"replSetStepUp": 1},
        {"replSetAbortPrimaryCatchUp": 1}, {"listDatabases": 1},
        {"replSetSyncFrom": address}, {"replSetSyncFrom": "localhost"},
        {"replSetSyncFrom": "bad:port"}, {"appendOplogNote": 1, "data": {}},
        {"replSetFreeze": 10}, {"replSetFreeze": 1}, {"replSetMaintenance": True},
    ]:
        compare(q)
    role(3)
    compare({"find": "rows", **preference}, db)
    compare({"replSetMaintenance": True})
    role(3)
    compare({"replSetMaintenance": False})
    role(3)
    compare({"replSetMaintenance": False})
    compare({"replSetMaintenance": False})
    role(2)
    compare({"replSetFreeze": 0})
    current, elected = role(1)
    assert elected["term"] == initial["term"] + 1
    assert current["electionId"] > start["electionId"]
    results.append(elected["electionCandidateMetrics"]["lastElectionReason"])
    assert raw({"find": "rows"}, db)["cursor"]["firstBatch"] == rows
    assert raw({"insert": "rows", "documents": [{"_id": 8}]}, db)["n"] == 1
    r = raw({"getMore": watch["id"], "collection": "rows", "maxTimeMS": 3000}, db)
    event, = r["cursor"]["nextBatch"]
    assert event["fullDocument"] == {"_id": 8}
    results.append(event["operationType"])
    raw({"killCursors": "rows", "cursors": [watch["id"]]}, db)

    compare({"replSetStepDown": 1, "force": True})
    _, automatic = role(1)
    assert automatic["term"] == elected["term"] + 1
    results.append(automatic["electionCandidateMetrics"]["lastElectionReason"])
    return results
