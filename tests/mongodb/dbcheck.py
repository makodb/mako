"""Check actual scan results, local health records, and replicated dbCheck batches."""
from contextlib import contextmanager
from datetime import datetime
import hashlib
import time

from bson import BSON, Binary, Int64, ObjectId, Timestamp
from pymongo import ReadPreference

DB = "consistency_scan"
NS = DB + ".rows"
HEALTH = "system.healthlog"
EXTRA = {"validateMode": "extraIndexKeysCheck", "secondaryIndex": "x_1"}
MISSING = {"validateMode": "dataConsistencyAndMissingIndexKeysCheck"}
DATA = [{"_id": i, "x": i % 3, "v": "a"} for i in range(5)]


def log(conn, preference=ReadPreference.PRIMARY):
    return conn.local.get_collection(HEALTH, read_preference=preference)


def marker(kind):
    return "dbCheck" + kind


def identity(value):
    assert isinstance(value, Binary) and len(value) == 16 and value.subtype == 4, value


def after(conn, offset, timeout=30):
    until = time.monotonic() + timeout
    current = log(conn)
    while True:
        rows = list(current.find().sort("$natural", 1).skip(offset))
        if rows and rows[-1]["operation"] == marker("Stop"):
            assert rows[0]["operation"] == marker("Start"), (offset, rows)
            assert all(r["operation"] == marker("Batch") for r in rows[1:-1])
            return rows
        if time.monotonic() >= until:
            raise AssertionError(("dbCheck did not finish", offset, rows[-5:]))
        time.sleep(0.025)


@contextmanager
def parameters(conn):
    previous = {}
    try:
        for key, value in [("dbCheckHealthLogEveryNBatches", 1), ("maxDbCheckMBperSec", 0)]:
            previous[key] = conn.admin.command({"setParameter": 1, key: value})["was"]
        yield
    finally:
        for key, value in previous.items():
            conn.admin.command({"setParameter": 1, key: value})


def setup(conn):
    conn.drop_database(DB)
    db = conn[DB]
    db.rows.insert_many(DATA)
    db.rows.create_index("x", name="x_1")
    return db.command({"listCollections": 1, "filter": {"name": "rows"}})["cursor"]["firstBatch"][0]["info"]["uuid"]


def normalize(row, uid, replicated):
    row = row.copy()
    assert isinstance(row.pop("_id"), ObjectId) and isinstance(row.pop("timestamp"), datetime)
    assert row["scope"] == ("collection" if row["severity"] == "error" else "cluster"), row
    if "namespace" in row:
        assert row["namespace"] == NS and row.pop("collectionUUID") == uid, row
    data = row.get("data", {}).copy()
    if data:
        row["data"] = data
    if "batchId" in data:
        identity(data.pop("batchId"))
    if "md5" in data:
        assert data["success"] and data["md5"]["expected"] == data["md5"]["found"]
        for key in ["count", "bytes", "nConsecutiveIdenticalIndexKeysSeenAtEnd"]:
            assert type(data[key]) is Int64, (key, data)
        optime, read = data.pop("optime"), data.pop("readTimestamp")
        assert type(optime["t"]) is Int64 and isinstance(read, Timestamp)
        if replicated:
            assert optime["t"] > 0 and optime["ts"] > read
        else:
            assert optime == {"ts": Timestamp(0, 0), "t": -1} and read == Timestamp(1, 0)
    if "error" in data:
        data["error"] = data["error"].replace(str(uid.as_uuid()), "<uuid>")
        if "batchId" in data["context"]:
            identity(data["context"].pop("batchId")["uuid"])
    return row


def inspect_oplog(conn, offset, rows, uid):
    query = {"o.dbCheck": {"$exists": True}}
    events = list(conn.local["oplog.rs"].find(query).sort("$natural", 1).skip(offset))
    assert [e["o"]["type"] for e in events] == ["start", *(["batch"] * (len(rows) - 2)), "stop"]
    result = []
    for entry, row in zip(events, rows, strict=True):
        assert entry["op"] == "c"
        body = entry["o"]
        data = row.get("data", {})
        if body["type"] == "batch":
            assert entry["ns"] == NS and entry["ui"] == uid
            assert body["md5"] == data["md5"]["found"]
            assert data["optime"] == {"ts": entry["ts"], "t": entry["t"]}
            assert body.pop("readTimestamp") == data["readTimestamp"]
            if "batchId" in body:
                assert body.pop("batchId") == data["batchId"]
                assert body["logBatchToHealthLog"]
                # Oplog bounds retain user-supplied names. Health rows use the index pattern.
                for field in ["batchStart", "batchEnd"]:
                    assert list(body[field].values()) == list(data[field].values()), (body, data)
        else:
            assert entry["ns"] == "admin.$cmd" and "ui" not in entry
            if "uuid" in body:
                assert body.pop("uuid") == uid
        if "secondaryIndexCheckParameters" in body:
            assert body["secondaryIndexCheckParameters"] == data["dbCheckParameters"]
        result.append(("oplog", body))
    return result


def check(conn, replicated):
    uid = setup(conn)
    identity(uid)
    db = conn[DB]
    results = []
    with parameters(conn):
        cases = [
            {}, {"maxDocsPerBatch": 2}, {"maxCount": 2}, {"maxSize": 1}, {"maxCount": 3, "maxDocsPerBatch": 2},
            {"start": {"_id": 1}, "end": {"_id": 3}, "maxDocsPerBatch": 1}, {"minKey": 1, "maxKey": 3},
            {"start": {"other": 2}, "end": {"x": 4}}, {"start": {"_id": 99}}, {"start": {"_id": 3}, "end": {"_id": 2}},
            {**MISSING, "bsonValidateMode": "kFull", "maxDocsPerBatch": 2}, {**MISSING, "maxDocsPerBatch": 3},
            {**EXTRA, "maxDocsPerBatch": 1}, {**EXTRA, "secondaryIndex": "_id_"},
            {**EXTRA, "skipLookupForExtraKeys": True, "start": {"x": 1}, "end": {"x": 2}},
            {"dbCheck": 1, "maxDocsPerBatch": 2}, {"batchWriteConcern": {"w": "majority"}},
            {**EXTRA, "secondaryIndex": "gone"}, {"batchWriteConcern": {"w": 2, "wtimeout": 100}},
        ]
        for i, options in enumerate(cases):
            n = log(conn).count_documents({})
            if replicated:
                offset = conn.local["oplog.rs"].count_documents({"o.dbCheck": {"$exists": True}})
            assert db.command({"dbCheck": "rows", **options})["ok"]
            rows = after(conn, n)
            if i == 0:
                data = rows[1]["data"]
                encoded = b"".join(BSON.encode(row) for row in DATA)
                assert data["count"] == len(DATA) and data["bytes"] == len(encoded)
                assert data["md5"]["found"] == hashlib.md5(encoded).hexdigest()
            if options.get("secondaryIndex") == "gone":
                assert rows[1]["severity"] == "warning" and "IndexNotFound" in rows[1]["data"]["error"]
            elif replicated and options.get("batchWriteConcern", {}).get("w") == 2:
                assert rows[-2]["severity"] == "error" and "UnsatisfiableWriteConcern" in rows[-2]["data"]["error"]
            elif replicated:
                results.extend(inspect_oplog(conn, offset, rows, uid))
            results.extend((i, normalize(row, uid, replicated)) for row in rows)
        catalog, = conn.local.command({"listCollections": 1, "filter": {"name": HEALTH}})["cursor"]["firstBatch"]
        assert catalog["options"] == {"capped": True, "size": 100_000_000, "autoIndexId": False}
        assert "idIndex" not in catalog and list(log(conn).list_indexes()) == []
        assert list(db.rows.find().sort("_id")) == DATA
        results.append(("health", catalog["options"]))
    return results


def index_scans(conn):
    db = conn[DB]
    results = []
    rows = [
        {"_id": 0, "x": 1, "y": [0, 2], "z": "York", "p": [0, 1]},
        {"_id": 1, "x": 3, "y": [1, 5], "z": "café", "p": [2, 3]},
        {"_id": 2, "x": 1, "y": [0, 3], "z": "Café", "p": [1, 2]},
        {"_id": 3, "x": 5, "z": "mumbai"},
        {"_id": 4, "y": [3], "z": "Paris"},
    ]
    specs = [
        {"key": {"x": 1}}, {"key": {"x": -1}}, {"key": {"x": 1, "y": -1}},
        {"key": {"x": -1, "y": 1}}, {"key": {"y": 1}}, {"key": {"x": 1}, "sparse": True},
        {"key": {"x": 1}, "partialFilterExpression": {"x": {"$gte": 2}}}, {"key": {"x": "hashed"}},
        {"key": {"z": 1}, "collation": {"locale": "en", "strength": 1}},
        {"key": {"z": "text"}}, {"key": {"p": "2dsphere"}}, {"key": {"$**": 1}},
        {"key": {"z": 1}, "unique": True}, {"key": {"y": -1}}, {"key": {"p": "2d"}},
        {"key": {"x": 1}, "hidden": True},
    ]
    with parameters(conn):
        for i, spec in enumerate(specs):
            db.rows.drop()
            db.rows.insert_many(rows)
            db.command({"createIndexes": "rows", "indexes": [{**spec, "name": "idx"}]})
            uid = db.command({"listCollections": 1, "filter": {"name": "rows"}})["cursor"]["firstBatch"][0]["info"]["uuid"]
            extra = {**EXTRA, "secondaryIndex": "idx"}
            cases = [MISSING, extra, {**extra, "maxDocsPerBatch": 2}]
            if i in (1, 2, 3):
                cases += [
                    {**extra, "start": {"x": 1}, "end": {"x": 3}},
                    {**extra, "start": {"x": 3}, "end": {"x": 1}},
                    {**extra, "start": {"x": 1, "y": 2}, "end": {"x": 3, "y": 1}},
                ]
            for j, opts in enumerate(cases):
                offset = log(conn).count_documents({})
                db.command({"dbCheck": "rows", **opts})
                events = after(conn, offset)
                if i in (9, 10, 11, 14):
                    if j == 0:
                        assert events[1]["data"]["count"] == len(rows)
                    else:
                        assert events[1]["severity"] == "warning" and "IndexOptionsConflict" in events[1]["data"]["error"]
                results.extend((i, j, normalize(r, uid, False)) for r in events)
    return results


def conformance(conn):
    from bson.raw_bson import RawBSONDocument

    rows = [
        {"_id": 3, "x": Binary(b"abc", 2)},
        {"_id": 1, "v": {"sub": Binary(b"a" * 16, 3)}},
        {"_id": 2, "a": [Binary(b"abc", 5)]},
        {"_id": 8, "x": Binary(b"test", 9)},
        {"_id": 9, "x": Binary(b"test", 51)},
        RawBSONDocument(BSON.encode({"_id": 6, "a": [{"s": "word"}]}).replace(b"word", b"wo\xffd")),
    ]
    db = conn[DB]
    results = []
    with parameters(conn):
        for kind, opts in enumerate([{}, {"capped": True, "size": 100000},
                                    {"clusteredIndex": {"key": {"_id": 1}, "name": "_id_", "unique": True}}]):
            db.rows.drop()
            db.command({"create": "rows", **opts})
            # A clustered health diagnostic embeds the entire document. Only
            # use UTF-8 strings in those rows so the driver can decode it.
            batch = rows[:-1] if kind == 2 else rows
            assert db.command({"insert": "rows", "documents": batch})["n"] == len(batch)
            uid = db.command({"listCollections": 1, "filter": {"name": "rows"}})["cursor"]["firstBatch"][0]["info"]["uuid"]
            cases = [{"bsonValidateMode": "kFull"}]
            cases += [{**MISSING, "bsonValidateMode": v} for v in ["kDefault", "kExtended", "kFull"]]
            cases += [{**EXTRA, "secondaryIndex": "_id_"}]
            for case, warnings in zip(cases, [0, 0, 4, 4 + int(kind != 2), int(kind == 2)], strict=True):
                n = log(conn).count_documents({})
                assert db.command({"dbCheck": "rows", **case})["ok"]
                events = after(conn, n)
                assert sum(r["severity"] == "warning" for r in events) == warnings, (case, events)
                if "secondaryIndex" not in case:
                    assert events[-2]["data"]["count"] == len(batch)
                    assert all("NonConformantBSON" in r["data"]["error"] for r in events[1:-2])
                results.extend((kind, normalize(r, uid, False)) for r in events)
    return results


def dbcheck_scans(addresses, client):
    runs = []
    for address in addresses:
        with client(address) as conn:
            try:
                runs.append(check(conn, False) + index_scans(conn) + conformance(conn))
            finally:
                conn.drop_database(DB)
    for a, b in zip(*runs, strict=True):
        assert BSON.encode({"v": a}) == BSON.encode({"v": b}), (a, b)
    return len(runs[0])


def voters(group, conn, client, reopened=False):
    """Check local re-execution at the recorded timestamp, including after restart."""
    db = conn[DB]
    if not reopened:
        uid = setup(conn)
        with parameters(conn):
            for options in [{"maxDocsPerBatch": 2}, MISSING, {**EXTRA, "maxDocsPerBatch": 2}]:
                offset = log(conn).count_documents({})
                assert db.command({"dbCheck": "rows", **options})["ok"]
                after(conn, offset)

            # Prevent one voter from applying the batch until a newer document
            # version exists. All three voters should hash the old snapshot.
            db.command({"insert": "barrier", "documents": [{"a": 1}],
                        "writeConcern": {"w": 3, "wtimeout": 15000}})
            lagging = group.hosts[(group.primary() + 1) % len(group.hosts)]
            with client(lagging) as secondary:
                assert secondary.admin.command({"fsync": 1, "lock": True})["lockCount"] == 1
                try:
                    offset = log(conn).count_documents({})
                    assert db.command({"dbCheck": "rows", "batchWriteConcern": {"w": 1}})["ok"]
                    after(conn, offset)
                    assert db.rows.update_one({"_id": 2}, {"$set": {"x": 37}}).modified_count == 1
                finally:
                    assert secondary.admin.command({"fsyncUnlock": 1})["lockCount"] == 0
    else:
        uid = db.command({"listCollections": 1, "filter": {"name": "rows"}})["cursor"]["firstBatch"][0]["info"]["uuid"]

    expected = []
    for size in [3, 1, 3, 1]:
        expected.extend([marker("Start"), *([marker("Batch")] * size), marker("Stop")])
    checks = []
    identities = None
    for host in group.hosts:
        with client(host) as peer:
            until = time.monotonic() + 30
            while True:
                rows = list(log(peer, ReadPreference.SECONDARY_PREFERRED).find({"namespace": NS}).sort("$natural", 1))
                if len(rows) >= len(expected) or time.monotonic() >= until:
                    break
                time.sleep(0.05)
            assert [r["operation"] for r in rows] == expected, (host, len(rows), rows[-2:])
            assert all(r["severity"] == "info" for r in rows), rows[-3:]
            batches = [r["data"] for r in rows if r["operation"] == marker("Batch")]
            ids = [(b["batchId"], b["optime"], b["readTimestamp"]) for b in batches]
            if identities is None:
                identities = ids
            assert ids == identities and len({b["batchId"] for b in batches}) == len(batches)
            assert batches[-1]["md5"]["found"] == hashlib.md5(b"".join(BSON.encode(row) for row in DATA)).hexdigest()
            checks.extend(normalize(r, uid, True) for r in rows)
    return checks


def controls(group, conn, client, poll):
    """Hold an acknowledgement to exercise queue limits, inspection and cancellation."""
    db = conn[DB]
    uid = db.command({"listCollections": 1, "filter": {"name": "rows"}})["cursor"]["firstBatch"][0]["info"]["uuid"]
    db.command({"insert": "barrier", "documents": [{"a": 2}], "writeConcern": {"w": 3, "wtimeout": 15000}})
    lagging = group.hosts[(group.primary() + 1) % len(group.hosts)]
    results = []

    def current(include_idle=True):
        return [r for r in conn.admin.command({"currentOp": 1, "$all": include_idle})["inprog"]
                if r.get("desc") == "dbCheck"]

    with client(lagging) as secondary, parameters(conn):
        cap = conn.admin.command({"setParameter": 1, "dbCheckMaxRunsOnQueue": 1})["was"]
        log_count = log(conn).count_documents({})
        assert secondary.admin.command({"fsync": 1, "lock": True})["lockCount"] == 1
        try:
            def recent():
                return list(log(conn).find().sort("$natural", 1).skip(log_count))

            options = {"maxDocsPerBatch": 1, "batchWriteConcern": {"w": 3, "wtimeout": 30000}}
            assert db.command({"dbCheck": "rows", **options})["ok"]
            poll(lambda: len(recent()) >= 2)
            op, = poll(current)
            assert not current(False)
            assert not op["active"] and not op["isFromUserConnection"] and "connectionId" not in op
            assert op["ns"] == NS and op["op"] == "none" and op["progress"] == {"done": 0, "total": 5}, op
            assert op["command"]["uuid"] == uid
            assert all(type(op["command"][k]) is Int64 for k in
                       ["maxDocsPerBatch", "maxBatchTimeMillis", "maxCount", "maxSize"])
            pipeline = [{"$currentOp": {"idleConnections": True}}, {"$match": {"desc": "dbCheck"}}]
            agg, = list(conn.admin.aggregate(pipeline))
            assert agg["opid"] == op["opid"] and agg["command"] == op["command"]
            assert db.command({"dbCheck": "rows", **options, **MISSING})["ok"]
            poll(lambda: len(recent()) >= 3)
            assert conn.admin.command({"killOp": 1, "op": op["opid"]})["ok"]
            poll(lambda: not current() and len(recent()) >= 5)
            start, batch, overflow, error, stop = recent()
            assert overflow["scope"] == "database" and overflow["severity"] == "error"
            assert overflow["msg"] == "too many dbcheck runs in queue"
            data = overflow["data"]
            assert data["dbCheckQueue"] == [op["command"]]
            assert data["dbCheckParameters"]["validateMode"] == MISSING["validateMode"]
            data["dbCheckQueue"][0].pop("uuid")
            results.append((op["progress"], op["msg"], data))
            assert error["data"]["error"] == "Interrupted: operation was interrupted", error
            results.extend(normalize(r, uid, True) for r in [start, batch, error, stop])
        finally:
            assert secondary.admin.command({"fsyncUnlock": 1})["lockCount"] == 0
            conn.admin.command({"setParameter": 1, "dbCheckMaxRunsOnQueue": cap})

        # An interrupt belongs only to the killed job. The next request must
        # run on the same worker and obtain acknowledgements from every voter.
        offset = log(conn).count_documents({})
        assert db.command({"dbCheck": "rows", "batchWriteConcern": {"w": 3, "wtimeout": 15000}})["ok"]
        rows = after(conn, offset)
        assert len(rows) == 3 and all(row["severity"] == "info" for row in rows)
        results.extend(normalize(r, uid, True) for r in rows)
    return results
