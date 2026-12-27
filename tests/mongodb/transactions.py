"""Driver-level and wire transaction tests on a disposable single-member set."""
import socket
import time

from bson import Binary, Int64, Timestamp
from pymongo import InsertOne, MongoClient, ReturnDocument, UpdateOne, WriteConcern
from pymongo.errors import DuplicateKeyError
from pymongo.read_concern import ReadConcern

from retry_writes import message, send


def identifier(n):
    return {"id": Binary(bytes.fromhex("18c0d707de0e4e84b0355af7") + n.to_bytes(4, "big"), 4)}


def driver(address, set_name):
    result = []
    with MongoClient(address, replicaSet=set_name, serverSelectionTimeoutMS=15000,
                     socketTimeoutMS=30000) as conn, conn.start_session() as session:
        db = conn.txn
        c = db.driver
        c.insert_many([{"_id": k, "n": k} for k in range(7)], session=session)
        result.append(c.find_one({"_id": 1}, session=session))
        with session.start_transaction(read_concern=ReadConcern("snapshot"),
                                       write_concern=WriteConcern(w="majority")):
            result.append(c.find_one_and_update({"_id": 1}, {"$inc": {"n": 2}}, session=session,
                                                return_document=ReturnDocument.AFTER))
            db.new.insert_one({"_id": 6}, session=session)
            result.append(c.distinct("n", session=session))
            result.append(c.count_documents({}, session=session))
            result.append(list(c.find(session=session).sort("_id").batch_size(2)))
            result.append(list(c.aggregate([{"$group": {"_id": None, "n": {"$sum": "$n"}}}],
                                           session=session)))
            result.append(list(db.new.aggregate([{"$lookup": {
                "from": "driver", "localField": "_id", "foreignField": "_id", "as": "row"
            }}], session=session)))
            result.append(conn.bulk_write([
                InsertOne({"_id": 20, "n": 20}, namespace="txn.driver"),
                UpdateOne({"_id": 2}, {"$inc": {"n": 1}}, namespace="txn.driver"),
            ], session=session).modified_count)
            assert c.find_one({"_id": 1})["n"] == 1 and db.new.find_one() is None
            assert c.find_one({"_id": 20}) is None
        committed = list(c.find(session=session).sort("_id"))
        assert committed[1]["n"] == 3 and committed[2]["n"] == 3 and committed[-1]["_id"] == 20
        result.append(committed)
        session.start_transaction()
        result.append(c.delete_many({"n": {"$gte": 3}}, session=session).deleted_count)
        result.append(c.update_many({}, {"$set": {"n": -1}}, session=session).modified_count)
        session.abort_transaction()
        assert list(c.find().sort("_id")) == committed
        try:
            with session.start_transaction():
                c.insert_one({"_id": 21}, session=session)
                c.insert_one({"_id": 1}, session=session)
        except DuplicateKeyError as exc:
            assert exc.code == 11000 and not exc.has_error_label("TransientTransactionError")
            result.append(exc.code)
        else:
            raise AssertionError("transactional duplicate key was accepted")
        assert c.find_one({"_id": 21}) is None

        attempts = []

        def competing(s):
            # A write after the first snapshot forces the driver's transaction
            # callback to restart. The second attempt sees the new value.
            row = c.find_one({"_id": 1}, session=s)
            attempts.append(row["n"])
            if len(attempts) > 2:
                raise AssertionError("transaction keeps restarting")
            if len(attempts) == 1:
                c.update_one({"_id": 1}, {"$inc": {"n": 3}})
            return c.update_one({"_id": 1}, {"$inc": {"n": 4}}, session=s).modified_count

        assert session.with_transaction(competing) == 1
        assert attempts == [3, 6] and c.find_one({"_id": 1})["n"] == 10
        result.append(attempts)
        with session.start_transaction():
            before = c.find_one({"_id": 1}, session=session)
            c.update_one({"_id": 1}, {"$inc": {"n": 3}})
            assert c.find_one({"_id": 1}, session=session) == before
            result.append(before)
        with conn.start_session(snapshot=True) as ss:
            prior = list(c.find(session=ss).sort("_id"))
            c.update_many({}, {"$inc": {"n": 3}})
            assert list(c.find(session=ss).sort("_id").batch_size(2)) == prior
            result.append(list(c.aggregate([{"$sort": {"_id": 1}}], session=ss)))
            result.append(c.distinct("n", session=ss))
        assert list(c.find().sort("_id")) != prior
        result.append(list(c.find().sort("_id")))
    return result

def command(number, q, *, sid=1, db="txn", start=False, transaction=True, **options):
    metadata = {"lsid": identifier(sid), "txnNumber": Int64(number), "$db": db}
    if transaction:
        metadata["autocommit"] = False
    if start:
        metadata["startTransaction"] = True
    return {**q, **metadata, **options}


def comparable(reply):
    if not reply.get("ok"):
        return (reply.get("code"), reply.get("codeName"), reply.get("errorLabels"))
    return {k: v for k, v in reply.items() if k not in
            ("$clusterTime", "operationTime", "opTime", "electionId", "topologyVersion")}


def counters(conn, address):
    admin = conn.admin
    results = []
    lifetime = "transactionLifetimeLimitSeconds"
    history = "minSnapshotHistoryWindowInSeconds"
    keys = ("retriedCommandsCount", "retriedStatementsCount", "transactionsCollectionWriteCount",
            "currentActive", "currentInactive", "currentOpen", "totalAborted", "totalCommitted",
            "totalStarted", "totalPrepared", "totalPreparedThenCommitted",
            "totalPreparedThenAborted", "currentPrepared")

    def status():
        data = admin.command({"serverStatus": 1, "none": 1, "transactions": 1})["transactions"]
        assert all(isinstance(data.get(key), Int64) for key in keys), data
        return {key: data[key] for key in keys}

    before = status()

    def sample():
        data = status()
        assert data["currentOpen"] == data["currentActive"] + data["currentInactive"]
        assert data["totalStarted"] == data["totalCommitted"] + data["totalAborted"] + data["currentOpen"]
        results.append({k: v - before[k] for k, v in data.items()})

    def execute(n, q, **options):
        if "commitTransaction" in q or "abortTransaction" in q or "bulkWrite" in q:
            options["db"] = "admin"
        response = send(address, command(n, q, sid=74, **options))
        results.append(comparable(response))
        sample()
        return response

    def inserts(*ids):
        return {"insert": "metrics", "documents": [{"_id": k, "n": 0} for k in ids]}

    commit, abort = {"commitTransaction": 1}, {"abortTransaction": 1}
    find = {"find": "metrics", "filter": {"_id": 0}}
    results.append(comparable(admin.command({"getParameter": {"showDetails": True},
                                             lifetime: 1, history: 1})))
    for n, q in enumerate([
        inserts(0, 1, 2),
        {"update": "metrics", "updates": [{"q": {"_id": k}, "u": {"$inc": {"n": 1}}}
                                          for k in (0, 1, 2, 99)]},
        {"delete": "metrics", "deletes": [{"q": {"_id": k}, "limit": 1} for k in (1, 2)]},
        {"bulkWrite": 1, "nsInfo": [{"ns": "txn.metrics"}],
         "ops": [{"insert": 0, "document": {"_id": k}} for k in (1, 2)]},
        {**inserts(3, 0, 4), "ordered": False},
        {"findAndModify": "metrics", "query": {"_id": 0}, "update": {"$inc": {"n": 1}}, "new": True},
    ], 1):
        for _ in range(2):
            assert execute(n, q, transaction=False)["ok"]
    execute(7, inserts(7), start=True)
    execute(7, find)
    execute(7, commit)
    execute(7, commit)
    execute(8, find, start=True)
    execute(8, commit)
    execute(9, inserts(9), start=True)
    execute(10, find, start=True)
    execute(10, abort)
    execute(11, inserts(0), start=True)
    execute(11, commit)
    execute(12, inserts(12), start=True)
    admin.command({"killSessions": [identifier(74)]})
    assert execute(12, commit)["code"] == 251
    results.append(comparable(admin.command({"setParameter": 1, lifetime: 1})))
    try:
        execute(13, inserts(13), start=True)
        deadline = time.monotonic() + 10
        while status()["currentOpen"]:
            assert time.monotonic() < deadline, status()
            time.sleep(0.1)
        sample()
        response = execute(13, commit)
        assert response["code"] == 251 and response["errorLabels"] == ["TransientTransactionError"]
        results.append(list(conn.txn.metrics.find().sort("_id")))
    finally:
        results.append(comparable(admin.command({"setParameter": 1, lifetime: 60})))
    return results


def statements(conn, address):
    results = []
    rows = conn.txn.rows
    rows.insert_many([{"_id": k, "n": k} for k in range(6)])
    commit = {"commitTransaction": 1}
    abort = {"abortTransaction": 1}
    find = {"find": "rows", "sort": {"_id": 1}}

    def insert(*ids):
        return {"insert": "rows", "documents": [{"_id": k, "n": 0} for k in ids]}

    def run(n, q, code=None, **options):
        if "commitTransaction" in q or "abortTransaction" in q or "bulkWrite" in q:
            options.setdefault("db", "admin")
        reply = send(address, command(n, q, **options))
        if code is None:
            assert reply.get("ok") == 1, (q, reply)
        else:
            assert reply.get("code") == code, (q, reply)
        results.append(comparable(reply))
        return reply

    run(1, commit, 251)
    run(1, abort, 251)
    run(1, insert(12), 251)
    run(1, insert(12), start=True)
    run(1, find)
    assert rows.find_one({"_id": 12}) is None
    run(1, commit, writeConcern={"w": "majority"})
    run(1, commit)
    run(1, abort, 256)
    run(1, find, 256)
    run(1, find, 117, start=True)
    run(1, insert(13), 217, transaction=False)
    run(2, insert(13), start=True)
    run(2, abort)
    run(2, abort, 251)
    run(2, commit, 251)
    run(2, insert(14), 117, start=True)
    run(3, find, start=True)
    run(3, commit)
    run(3, commit)
    assert conn.config.transactions.find_one({"_id.id": identifier(1)["id"]})["txnNum"] == 1
    run(4, insert(15), start=True)
    failed = run(4, {**insert(16, 1, 17), "ordered": False})
    assert failed["n"] == 1 and failed["writeErrors"][0]["index"] == 1
    run(4, find, 251)
    run(4, commit, 251)
    run(5, insert(18), start=True)
    run(6, find, start=True)
    run(5, commit, 225)
    run(6, abort)
    run(6, insert(19), 217, transaction=False)
    run(7, insert(20), transaction=False)
    run(7, find, 117, start=True)
    run(7, commit, 251)
    for n, q in enumerate([{"count": "rows"}, {"listCollections": 1}, {"listIndexes": "rows"},
                           {"drop": "rows"}, {"dropDatabase": 1}, {"ping": 1},
                           {"explain": find}, {"aggregate": "rows", "pipeline": [{"$out": "sink"}], "cursor": {}},
                           {"aggregate": "rows", "pipeline": [{"$merge": "sink"}], "cursor": {}},
                           {"killCursors": "rows", "cursors": [Int64(1)]}], 8):
        run(n, q, 263, start=True)
    run(18, find, 72, startTransaction=False)
    run(19, find, 72, txnRetryCounter=0)
    run(20, commit, 263, start=True)
    run(21, abort, 263, start=True)
    run(22, find, 263, start=True, db="local")
    run(23, find, 263, start=True, db="config")
    run(24, find, 72, start=True, readConcern={"level": "linearizable"})
    run(25, find, 72, start=True, readConcern={"level": "available"})
    run(26, find, 72, start=True, writeConcern={"w": 1})
    run(27, insert(21), 72, start=True, writeConcern={"w": 1})
    run(28, find, start=True, readConcern={"level": "majority"})
    run(28, find, 72, readConcern={"level": "local"})
    run(28, commit)
    run(29, find, start=True, readConcern={"level": "local"})
    run(29, insert(21), 72, writeConcern={"w": 1})
    run(29, commit)
    run(30, find, start=True)
    run(30, {"aggregate": "rows", "pipeline": [{"$bad": 1}], "cursor": {}}, 40324)
    run(30, commit)
    run(31, {**find, "filter": {"n": {"$bad": 1}}}, 2, start=True)
    run(31, commit, 251)
    run(32, find, start=True)
    run(32, commit, 72, commitTimestamp=Timestamp(10, 1))
    run(33, {"bulkWrite": 1, "ops": [{"insert": 0, "document": {"_id": 29}},
                                      {"insert": 0, "document": {"_id": 1}}],
             "nsInfo": [{"ns": "txn.rows"}]}, start=True)
    run(33, commit, 251)
    run(34, {"create": "created"}, start=True)
    ix = {"createIndexes": "created", "indexes": [{"name": "n_1", "key": {"n": 1}}]}
    run(34, ix)
    run(34, {"insert": "created", "documents": [{"_id": 1, "n": 3}]})
    run(34, commit)
    run(35, {**ix, "createIndexes": "rows"}, 263, start=True)
    run(36, {"create": "snap"}, 72, start=True, readConcern={"level": "snapshot"})
    run(37, {"create": "view", "viewOn": "rows", "pipeline": []}, 263, start=True)
    run(38, {"create": "events", "timeseries": {"timeField": "t"}}, 263, start=True)
    run(39, {"create": "rows"}, 48, start=True)
    run(40, find, startOrContinueTransaction=True)
    run(40, find, 117, startOrContinueTransaction=True)
    run(40, commit)
    run(41, find, start=True, apiVersion="1")
    run(41, find, 347)
    run(41, abort, apiVersion="1")
    run(42, find, start=True)
    run(42, {"update": "rows", "updates": [{"q": {"_id": 1}, "u": {"$inc": {"n": 2}}}]})
    run(42, abort)
    results.append(list(rows.find().sort("_id")))
    results.append(list(conn.txn.created.find().hint("n_1")))
    assert [row["_id"] for row in results[-2]] == [0, 1, 2, 3, 4, 5, 12, 20]
    return results

def cursors(conn, address):
    results = []
    c = conn.txn.cursor_rows
    c.insert_many([{"_id": k, "n": k} for k in range(8)])
    q = {"find": "cursor_rows", "sort": {"_id": 1}, "batchSize": 2}

    def step(query, n=None, *, start=False, code=None):
        envelope = ({**query, "lsid": identifier(2), "$db": "txn"} if n is None else
                    command(n, query, start=start, sid=2, db="admin" if "Transaction" in next(iter(query)) else "txn"))
        reply = send(address, envelope)
        if code is not None:
            assert reply.get("code") == code, (query, reply)
        else:
            assert reply.get("ok") == 1, (query, reply)
        check = comparable(reply)
        if "cursor" in check:
            check = {**check, "cursor": {**check["cursor"], "id": bool(check["cursor"]["id"])}}
        results.append(check)
        return reply

    def more(row):
        return {"getMore": row["cursor"]["id"], "collection": "cursor_rows", "batchSize": 2}

    r = step(q, 1, start=True)
    c.update_many({}, {"$inc": {"n": 100}})
    step(more(r), code=50740)
    r = step(more(r), 1)
    assert [v["n"] for v in r["cursor"]["nextBatch"]] == [2, 3]
    step({"commitTransaction": 1}, 1)
    step(more(r), code=50740)
    r = step(q)
    step(q, 2, start=True)
    step(more(r), 2, code=50739)
    step({"commitTransaction": 1}, 2, code=251)
    step(more(r))
    r = step(q, 3, start=True)
    step(q, 4, start=True)
    step(more(r), 4, code=50741)
    step({"abortTransaction": 1}, 4, code=251)
    return results


def recover(conn, address, restart):
    rows = conn.txn.decisions
    commit = command(1, {"commitTransaction": 1}, sid=3, db="admin")
    change = command(1, {"update": "decisions", "updates": [
        {"q": {"_id": 1}, "u": {"$inc": {"n": 10}}}]}, sid=3, start=True)
    if not restart:
        rows.insert_one({"_id": 1, "n": 5})
        assert send(address, change)["nModified"] == 1
        assert rows.find_one()["n"] == 5
        host, port = address.rsplit(":", 1)
        with socket.create_connection((host, int(port)), timeout=30) as sock:
            sock.sendall(message(commit))
            deadline = time.monotonic() + 20
            while rows.find_one()["n"] != 15:
                if time.monotonic() >= deadline:
                    raise RuntimeError("commit did not become visible")
                time.sleep(0.02)
    repeated = send(address, commit)
    assert repeated["ok"] == 1, repeated
    assert rows.find_one()["n"] == 15
    record = conn.config.transactions.find_one({"_id.id": identifier(3)["id"]})
    assert record["txnNum"] == 1 and record["state"] == "committed"
    if not restart:
        uncommitted = command(1, {"insert": "decisions", "documents": [{"_id": 2}]},
                              sid=4, start=True)
        assert send(address, uncommitted)["n"] == 1
    else:
        assert rows.find_one({"_id": 2}) is None
        abandoned = send(address, command(1, {"commitTransaction": 1}, sid=4, db="admin"))
        assert abandoned["code"] == 251 and abandoned["errorLabels"] == ["TransientTransactionError"]
    return [comparable(repeated), record["state"], list(rows.find())]

def snapshots(conn, address):
    results = []
    db = conn.txn
    c = db.history
    documents = [{"_id": i, "n": i} for i in range(6)]
    c.insert_many(documents)
    old = conn.admin.command("ping")["operationTime"]
    c.update_many({}, {"$inc": {"n": 10}})
    after = conn.admin.command("ping")["operationTime"]
    assert after > old
    old_rc = {"level": "snapshot", "atClusterTime": old}
    q = {"find": "history", "sort": {"_id": 1}}

    def snapshot(query, rc=old_rc):
        reply = send(address, {**query, "readConcern": rc, "$db": "txn"})
        assert reply["ok"] == 1, (query, reply)
        body = reply.get("cursor", reply)
        assert body.get("atClusterTime") == old, body
        data = body.get("firstBatch", body.get("nextBatch", body.get("values")))
        results.append(data)
        return body

    cursor = snapshot({**q, "batchSize": 2})
    c.delete_one({"_id": 5})
    batch = snapshot({"getMore": cursor["id"], "collection": "history", "batchSize": 2},
                     {"level": "snapshot"})
    last = snapshot({"getMore": batch["id"], "collection": "history"})
    assert cursor["firstBatch"] + batch["nextBatch"] + last["nextBatch"] == documents
    snapshot({"aggregate": "history", "pipeline": [{"$sort": {"_id": 1}}], "cursor": {}})
    snapshot({"distinct": "history", "key": "n"})
    assert results[-2] == documents and results[-1] == list(range(6))
    for op in ("$out", "$merge"):
        dest = "snapshot_" + op[1:]
        body = db.command({"aggregate": "history", "pipeline": [{"$sort": {"_id": 1}}, {op: dest}],
                           "cursor": {}, "readConcern": {"level": "snapshot"}})
        assert isinstance(body["cursor"]["atClusterTime"], Timestamp)
        copied = list(db[dest].find().sort("_id"))
        assert copied == list(c.find().sort("_id"))
        results.append(copied)
    for concern in [{"afterClusterTime": after}, {"level": "majority", "afterClusterTime": after},
                    {"level": "linearizable"}, {"level": "local"}]:
        result = db.command({**q, "readConcern": concern})["cursor"]["firstBatch"]
        assert result == list(c.find().sort("_id"))
        results.append(result)
    future = Timestamp(after.time + 86400, 1)
    for query, concern, code in [
            (q, {"level": "snapshot", "atClusterTime": Timestamp(1, 1)}, 239),
            (q, {"afterClusterTime": future}, 72),
            (q, {"level": "snapshot", "atClusterTime": future}, 72),
            ({"count": "history"}, {"level": "snapshot"}, 72)]:
        result = send(address, {**query, "readConcern": concern, "maxTimeMS": 1500, "$db": "txn"})
        assert result.get("code") == code, result
        results.append(comparable(result))
    return results
