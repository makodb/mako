"""Check clock metadata and the applied watermark on a quiet replica."""
import time

from bson import Binary, Int64, Timestamp

from retry_writes import send


def check(address):
    results = []

    def ask(doc, error=None, db="admin"):
        r = send(address, {**doc, "$db": db})
        assert r.get("code") == error, r
        results.append((r["ok"], r.get("codeName")))
        return r

    settings = ask({"getParameter": 1, "periodicNoopIntervalSecs": 1, "writePeriodicNoops": 1,
                    "maxAcceptableLogicalClockDriftSecs": 1})
    assert settings["periodicNoopIntervalSecs"] == 1 and not settings["writePeriodicNoops"]
    assert settings["maxAcceptableLogicalClockDriftSecs"] == Int64(120)
    now = settings["operationTime"]
    for metadata, code in [
        ({}, 40414), ({"clusterTime": "late"}, 14),
        ({"clusterTime": now, "signature": {"hash": Binary(b"short"), "keyId": Int64(0)}}, 12),
        ({"clusterTime": Timestamp(now.time + 5000, 1)}, 205),
        ({"clusterTime": Timestamp(now.time, 2**31)}, 40484),
    ]:
        ask({"ping": 1, "$clusterTime": metadata}, code)
    ahead = Timestamp(now.time + 60, 1)
    r = ask({"ping": 1, "$clusterTime": {"clusterTime": ahead}})
    assert r["$clusterTime"]["clusterTime"] >= ahead
    assert r["operationTime"] < ahead
    # A second connection sees the logical time but cannot read data at
    # that time until the primary has published a newer commit.
    r = ask({"ping": 1})
    assert r["$clusterTime"]["clusterTime"] >= ahead
    r = ask({"insert": "ticks", "documents": [{"_id": 0}]}, db="clocks")
    at = r["operationTime"]
    assert at > ahead
    r = ask({"find": "ticks", "readConcern": {"level": "majority", "afterClusterTime": ahead},
             "maxTimeMS": 5000}, db="clocks")
    assert r["cursor"]["firstBatch"] == [{"_id": 0}]

    def ticks():
        q = {"find": "oplog.rs", "$db": "local", "limit": 1,
             "filter": {"op": "n", "o.msg": "periodic noop", "ts": {"$gt": at}}}
        return send(address, q)["cursor"]["firstBatch"]

    time.sleep(1.2)
    assert not ticks()
    assert not ask({"setParameter": 1, "writePeriodicNoops": True})["was"]
    deadline = time.monotonic() + 8
    while not ticks():
        assert time.monotonic() < deadline, "idle primary did not write a periodic no-op"
        time.sleep(.05)
    assert ask({"setParameter": 1, "writePeriodicNoops": False})["was"]
    results.append(ticks()[0]["o"])
    return results
