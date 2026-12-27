"""Retryable writes on a disposable, single-primary deployment."""
import socket
import struct
import time
from concurrent.futures import ThreadPoolExecutor

from bson import BSON, Binary, Int64, Timestamp
from pymongo import DeleteOne, InsertOne, MongoClient, ReturnDocument, UpdateOne, monitoring
from pymongo.errors import OperationFailure


class Requests(monitoring.CommandListener):
    def __init__(self):
        self.operations = []

    def started(self, event):
        if event.command_name in ("insert", "update", "delete", "findAndModify", "bulkWrite"):
            self.operations.append((event.command_name, isinstance(event.command.get("txnNumber"), Int64)))

    def succeeded(self, event):
        pass

    def failed(self, event):
        pass


def driver(address, set_name):
    requests = Requests()
    with MongoClient(address, replicaSet=set_name, event_listeners=[requests],
                     serverSelectionTimeoutMS=20000, socketTimeoutMS=30000) as conn:
        c = conn.retries.driver
        c.insert_one({"_id": 1, "n": 3})
        c.insert_many([{"_id": 2, "n": 4}, {"_id": 3, "n": 5}])
        assert c.update_one({"_id": 1}, {"$inc": {"n": 2}}).modified_count == 1
        assert c.find_one_and_update({"_id": 2}, {"$inc": {"n": 3}},
                                     return_document=ReturnDocument.AFTER)["n"] == 7
        assert c.delete_one({"_id": 3}).deleted_count == 1
        assert c.replace_one({"_id": 2}, {"n": 12}).modified_count == 1
        assert c.find_one_and_replace({"_id": 2}, {"n": 14})["n"] == 12
        assert c.find_one_and_delete({"_id": 2})["n"] == 14
        bulk = conn.bulk_write([
            InsertOne({"_id": 2, "n": 5}, namespace="retries.driver"),
            UpdateOne({"_id": 1}, {"$inc": {"n": 1}}, namespace="retries.driver"),
            DeleteOne({"_id": 2}, namespace="retries.driver"),
            InsertOne({"_id": 3, "n": 4}, namespace="retries.other"),
        ], verbose_results=True)
        assert [bulk.inserted_count, bulk.modified_count, bulk.deleted_count] == [2, 1, 1]
        assert len(requests.operations) == 9 and all(op[1] for op in requests.operations), requests.operations
        values = list(c.find())
        assert values == [{"_id": 1, "n": 6}], values
        return [requests.operations, values, list(conn.retries.other.find())]


def ordinary(address, set_name):
    results = []
    with MongoClient(address, replicaSet=set_name, retryWrites=False,
                     serverSelectionTimeoutMS=20000, socketTimeoutMS=30000) as conn, \
            conn.start_session(causal_consistency=False) as session:
        db = conn.retries

        def run(number, command, *, code=None, **options):
            try:
                reply = (conn.admin if "bulkWrite" in command else db).command(
                    {**command, "txnNumber": Int64(number), **options}, session=session)
            except OperationFailure as exc:
                assert exc.code == code, (number, command, exc.details)
                results.append((code, exc.details["codeName"], exc.details.get("errorLabels")))
                return
            assert code is None, (number, command, reply)
            assert isinstance(reply["operationTime"], Timestamp)
            results.append({k: v for k, v in reply.items()
                            if k not in ("$clusterTime", "operationTime", "opTime", "electionId")})
            return reply

        def insert(*keys):
            return {"insert": "rows", "documents": [{"_id": k, "n": 0} for k in keys]}

        def update(k, **options):
            return {"q": {"_id": k}, "u": {"$inc": {"n": 1}}, **options}

        def delete(k, limit=1):
            return {"q": {"_id": k}, "limit": limit}

        def twice(n, command, **options):
            run(n, command, **options)
            run(n, command, **options)

        twice(1, insert(1, 2))
        run(1, insert(3, 4), stmtIds=[0, 7])
        twice(2, insert(1, 5, 6), stmtId=10, ordered=False)
        twice(3, {"update": "rows", "updates": [update(1), update(99), update(7, upsert=True)]},
              stmtIds=[12, 9, 3])
        run(3, {"update": "rows", "updates": [update(7), update(1), update(1)]}, stmtIds=[3, 12, 5])
        twice(4, {"update": "rows", "updates": [update(1, multi=True), update(2)]}, ordered=False)
        twice(5, {"delete": "rows", "deletes": [delete(1, 0), delete(4), delete(99)]}, ordered=False)
        twice(6, {"update": "rows", "updates": [{"q": {"_id": 1}, "u": {"$inc": {"n": 0}}}]})
        modify = {"findAndModify": "rows", "query": {"_id": 1}, "update": {"$inc": {"n": 3}}}
        twice(7, modify, stmtId=3)
        twice(8, modify, new=True)
        twice(9, {**modify, "query": {"_id": 52}}, upsert=True)
        twice(10, {"findAndModify": "rows", "query": {"_id": 5}, "remove": True})
        twice(11, {"findAndModify": "rows", "query": {"_id": 55}, "remove": True})
        run(10, insert(15), code=225)
        twice(12, insert(15), stmtId=-1)
        run(13, insert(16), stmtIds=[], code=16)
        run(14, insert(16), stmtId=1, stmtIds=[1], code=72)
        run(15, insert(16), stmtId=Int64(2), code=14)
        run(16, insert(16), stmtIds=[-2], code=72)
        run(17, insert(16), stmtIds=["bad"], code=14)
        run(18, modify, stmtIds=[5], code=40415)
        run(19, insert(16), autocommit=True, code=72)
        run(20, insert(16), startTransaction=True, code=72)
        run(21, insert(16), txnRetryCounter=0, code=72)
        run(22, {"find": "rows"}, code=50768)
        run(23, {"ping": 1}, code=50889)
        run(-1, insert(16), code=72)
        bulk = {"bulkWrite": 1, "nsInfo": [{"ns": "retries.rows"}, {"ns": "retries.more"}]}
        twice(24, {**bulk, "ops": [
            {"insert": 0, "document": {"_id": 1}},
            {"insert": 1, "document": {"_id": 4}},
            {"update": 0, "filter": {"_id": 1}, "updateMods": {"$inc": {"n": 4}}},
            {"delete": 0, "filter": {"_id": 7}},
        ]}, ordered=False, stmtIds=[40, 50, 10, 26])
        twice(25, {**bulk, "ops": [
            {"update": 0, "filter": {}, "updateMods": {"$inc": {"n": 5}}, "multi": True},
            {"delete": 0, "filter": {}, "multi": True},
            {"delete": 1, "filter": {"_id": 4}},
        ]}, ordered=False)
        twice(26, {**bulk, "ops": [
            {"update": 1, "filter": {"_id": 6}, "updateMods": {"$set": {"n": 1}}, "upsert": True},
            {"delete": 0, "filter": {"_id": 99}},
        ]}, errorsOnly=True)
        row = conn.config.transactions.find_one({"_id.id": session.session_id["id"]})
        assert row and row["txnNum"] == 26 and row["lastWriteOpTime"]["t"] > 0, row
        assert isinstance(row["txnNum"], Int64) and isinstance(row["lastWriteOpTime"]["ts"], Timestamp)
        results += [row["txnNum"], list(db.rows.find().sort("_id")), list(db.more.find().sort("_id"))]
    return results

def message(command):
    body = struct.pack("<IB", 0, 0) + BSON.encode(command)
    return struct.pack("<iiii", 16 + len(body), 11, 0, 2013) + body


def send(address, command):
    host, port = address.rsplit(":", 1)
    with socket.create_connection((host, int(port)), timeout=30) as sock:
        sock.sendall(message(command))
        with sock.makefile("rb") as stream:
            size, _, response_to, opcode = struct.unpack("<iiii", stream.read(16))
            assert (response_to, opcode) == (11, 2013)
            body = stream.read(size - 16)
            assert body[4] == 0 and len(body) == size - 16
            return BSON(body[5:]).decode()


def recovery(conn, address, session_id, restart):
    """Lose the first response after observing commit on a second connection."""
    rows = conn.retries.recovery
    command = {"findAndModify": "recovery", "query": {"_id": 1},
               "update": {"$inc": {"n": 3}}, "new": True, "lsid": {"id": session_id},
               "txnNumber": Int64(42), "stmtId": 7, "$db": "retries"}
    if not restart:
        rows.insert_one({"_id": 1, "n": 1})
        host, port = address.rsplit(":", 1)
        with socket.create_connection((host, int(port)), timeout=30) as sock:
            sock.sendall(message(command))
            deadline = time.monotonic() + 20
            while rows.find_one({"_id": 1})["n"] != 4:
                if time.monotonic() >= deadline:
                    raise RuntimeError("write was not visible while the reply was unread")
                time.sleep(0.02)
        rows.update_one({"_id": 1}, {"$inc": {"n": 5}})
    replay = send(address, command)
    assert replay.get("retriedStmtId") == 7 and replay["value"] == {"_id": 1, "n": 4}, replay
    current = rows.find_one({"_id": 1})
    assert current["n"] == 9, current
    stale = send(address, {**command, "txnNumber": Int64(41)})
    assert stale["code"] == 225, stale
    return [replay["value"], replay["lastErrorObject"], replay["retriedStmtId"], current, stale["code"]]


def concurrent(conn, address):
    c = conn.retries.concurrent
    c.insert_one({"_id": 1, "n": 0})
    command = {"update": "concurrent",
               "updates": [{"q": {"_id": 1}, "u": {"$inc": {"n": 1}}}],
               "lsid": {"id": Binary(bytes.fromhex("3f95e7ee5af04c2494bd9c669af2c665"), 4)},
               "txnNumber": Int64(1), "$db": "retries"}
    with ThreadPoolExecutor(max_workers=8) as pool:
        replies = list(pool.map(lambda _: send(address, command), range(16)))
    for reply in replies:
        assert reply.get("nModified") == 1 and reply.get("n") == 1, reply
    repeated = sum(reply.get("retriedStmtIds") == [0] for reply in replies)
    assert repeated == len(replies) - 1, replies
    row = c.find_one({"_id": 1})
    assert row["n"] == 1, row
    return [repeated, row]
