"""Chained OP_MSG replies for streamed cursors and topology monitoring."""
import struct
import time

from bson import BSON, Int64, ObjectId
from pymongo import CursorType, MongoClient

from compression_wire import compressed, connection, document, receive
from retry_writes import send

EXHAUST = 1 << 16
DB = "stream_wire"


def reply(reader, previous, compressor=None, checksum=0):
    message = receive(reader)
    assert message and message["opcode"] == 2013 and message["response_to"] == previous, message
    assert message["compressor"] == compressor
    # receive() also validates CRC-32C on every uncompressed logical frame.
    assert message["flags"] in (checksum, checksum | 2), message["flags"]
    current, = struct.unpack_from("<i", bytes.fromhex(message["frame"][:16]), 4)
    return current, bool(message["flags"] & 2), BSON(bytes.fromhex(message["reply"])).decode()


def ping(sock, reader):
    sock.sendall(document({"ping": 1, "$db": "admin"}, 600))
    _, more, r = reply(reader, 600)
    assert r["ok"] and not more


def streamed_cursor(address, compressor, checksum, batch_size):
    q = {"find": "rows", "sort": {"_id": 1}, "batchSize": 1, "$db": DB}
    with connection(address) as sock, sock.makefile("rb") as reader:
        sock.sendall(document(q, 101, EXHAUST))
        _, more, initial = reply(reader, 101)
        assert not more
        cursor = initial["cursor"]
        assert cursor["firstBatch"] == [{"_id": 0}]
        follow = {"getMore": cursor["id"], "collection": "rows", "batchSize": batch_size, "$db": DB}
        encoded = document(follow, 102, EXHAUST | checksum)
        sock.sendall(compressed(encoded, compressor) if compressor is not None else encoded)
        previous = 102
        seen = set()
        pages = []
        while True:
            previous, more, r = reply(reader, previous, compressor, checksum)
            assert previous not in seen and len(seen) < 15
            seen.add(previous)
            current = r["cursor"]
            assert current["ns"] == DB + ".rows"
            assert (current["id"] == cursor["id"] if more else current["id"] == 0)
            pages.append(current["nextBatch"])
            if not more:
                break
        ping(sock, reader)
    assert [row["_id"] for page in pages for row in page] == list(range(1, 9))
    return pages


def monitor(address, name, replica=False):
    first = send(address, {name: 1, "$db": "admin"})
    now = first["topologyVersion"]
    assert isinstance(now["processId"], ObjectId) and isinstance(now["counter"], Int64)
    assert ("isWritablePrimary" in first) == (name == "hello")
    assert ("ismaster" in first) == (name != "hello")
    assert "helloOk" not in first
    data = []
    with connection(address) as sock, sock.makefile("rb") as reader:
        mismatched = {**now, "processId": ObjectId()}
        for args in [
            {}, {"topologyVersion": now}, {"maxAwaitTimeMS": 1},
            {"topologyVersion": {}, "maxAwaitTimeMS": 1},
            {"topologyVersion": {**now, "counter": 1}, "maxAwaitTimeMS": 1},
            {"topologyVersion": {**now, "counter": Int64(-1)}, "maxAwaitTimeMS": 1},
            {"topologyVersion": True, "maxAwaitTimeMS": 1},
            {"maxAwaitTimeMS": False}, {"maxAwaitTimeMS": -2},
        ]:
            sock.sendall(document({name: 1, **args, "$db": "admin"}, 501, EXHAUST))
            _, more, r = reply(reader, 501)
            assert not more and not r.get("ok")
            data.append((r["code"], r["codeName"], r["errmsg"]))
        future = {**now, "counter": Int64(now["counter"] + 1000)}
        r = send(address, {name: 1, "topologyVersion": future, "maxAwaitTimeMS": 10, "$db": "admin"})
        data.append((r["code"], r["codeName"]))
        ping(sock, reader)
        q = {name: 1, "topologyVersion": mismatched, "maxAwaitTimeMS": 50, "$db": "admin"}
        start = time.monotonic()
        sock.sendall(document(q, 502, EXHAUST | 1))
        previous, more, r = reply(reader, 502, checksum=1)
        assert more and r["topologyVersion"] == now
        following, more, r = reply(reader, previous, checksum=1)
        assert previous != following and more and time.monotonic() - start >= 0.35
        assert r["topologyVersion"] == now
        assert bool("setName" in r) == replica
        metric = "exhaustHello" if name == "hello" else "exhaustIsMaster"
        wait_for(address, lambda s: s["connections"][metric] > 0
                 and s["connections"]["awaitingTopologyChanges"] > 0)
        data.append((sorted(r), more))
    return data



def election(address):
    """Observe each stable role even if a server coalesces the intermediate wakeups."""
    def admin(q):
        return send(address, {**q, "$db": "admin"})

    first = admin({"hello": 1})
    old = first["topologyVersion"]
    assert first["isWritablePrimary"]
    results = []
    with connection(address) as sock, sock.makefile("rb") as reader:
        mismatched = {**old, "processId": ObjectId()}
        q = {"hello": 1, "topologyVersion": mismatched, "maxAwaitTimeMS": 15000, "$db": "admin"}
        sock.sendall(document(q, 601, EXHAUST))
        previous, more, r = reply(reader, 601)
        assert more and r["topologyVersion"] == old
        for change, role in [({"replSetStepDown": 60, "force": True}, "secondary"),
                             ({"replSetFreeze": 0}, "isWritablePrimary")]:
            assert admin(change)["ok"]
            for _ in range(10):
                previous, more, r = reply(reader, previous)
                new = r["topologyVersion"]
                assert more and new["processId"] == old["processId"] and new["counter"] > old["counter"]
                old = new
                if r[role]:
                    break
            assert r[role] and r["secondary"] != r["isWritablePrimary"]
            results.append((role, r["secondary"], r["isWritablePrimary"]))
            if role == "secondary":
                q = {"insert": "rows", "documents": [{"_id": 111}], "writeConcern": {"w": 0}, "$db": DB}
                with connection(address) as pending, pending.makefile("rb") as other:
                    try:
                        pending.sendall(document(q, 602, 2))
                        pending.sendall(document({"ping": 1, "$db": "admin"}, 603))
                        assert receive(other) is None
                    except (ConnectionResetError, BrokenPipeError):
                        pass
                results.append("closed")
    return results


def status(address):
    return send(address, {"serverStatus": 1, "none": 1, "metrics": 1, "connections": 1, "$db": "admin"})


def wait_for(address, condition):
    until = time.monotonic() + 6
    while True:
        reply_status = status(address)
        if condition(reply_status):
            return reply_status
        assert time.monotonic() < until, (reply_status.get("connections"),
                                         reply_status.get("metrics", {}).get("cursor"))
        time.sleep(0.02)


def tail(address, kill):
    def db(q):
        return send(address, {**q, "$db": DB})

    def opened(state):
        return state["metrics"]["cursor"]["open"]

    name = "kill" if kill else "disconnect"
    prior = opened(status(address))
    assert db({"create": name, "capped": True, "size": 4096})["ok"]
    assert db({"insert": name, "documents": [{"_id": 1}]})["n"] == 1
    initial = db({"find": name, "tailable": True, "awaitData": True})["cursor"]
    cursor = initial["id"]
    assert cursor and db({"insert": name, "documents": [{"_id": 2}]})["n"] == 1
    request = {"getMore": cursor, "collection": name, "maxTimeMS": 15000, "$db": DB}
    stop = {"killCursors": name, "cursors": [cursor]}
    results = []
    with connection(address) as sock, sock.makefile("rb") as reader:
        sock.sendall(document(request, 305, EXHAUST))
        current, more, r = reply(reader, 305)
        assert more and r["cursor"]["nextBatch"] == [{"_id": 2}]
        snapshot = opened(wait_for(address, lambda s: opened(s)["pinned"] > prior["pinned"]))
        results.append((snapshot["singleTarget"], snapshot["multiTarget"]))
        if kill:
            assert db(stop)["cursorsKilled"] == [cursor]
            _, more, r = reply(reader, current)
            assert not more and r["code"] == 237
            results.append((r["code"], r["codeName"], r["errmsg"]))
            ping(sock, reader)
    wait_for(address, lambda s: opened(s)["pinned"] <= prior["pinned"])
    assert db(stop)["cursorsNotFound"] == [cursor]
    results.append(True)
    return results


def run(address):
    results = []
    send(address, {"dropDatabase": 1, "$db": DB})
    inserted = send(address, {"insert": "rows", "documents": [{"_id": i} for i in range(9)], "$db": DB})
    assert inserted["n"] == 9
    for compressor in [None, 1, 2, 3]:
        for check in [0, 1]:
            for size in [2, 3]:
                results.append(streamed_cursor(address, compressor, check, size))
    with connection(address) as sock, sock.makefile("rb") as reader:
        q = {"getMore": Int64(123456), "collection": "rows", "$db": DB}
        sock.sendall(document(q, 111, EXHAUST))
        _, more, reply_error = reply(reader, 111)
        assert not more
        results.append((reply_error["code"], reply_error["errmsg"]))
        ping(sock, reader)
    for name in ["hello", "isMaster"]:
        results += monitor(address, name)
    results += tail(address, False)
    results += tail(address, True)
    for algorithms in [[], ["zlib"]]:
        with MongoClient(address, directConnection=True, compressors=algorithms,
                         serverSelectionTimeoutMS=10000, socketTimeoutMS=10000) as driver:
            with driver[DB].rows.find(cursor_type=CursorType.EXHAUST, batch_size=2) as cursor:
                results.append([row["_id"] for row in cursor])
            assert results[-1] == list(range(9))
            assert driver.admin.command("ping")["ok"]
    send(address, {"dropDatabase": 1, "$db": DB})
    return results


def exhaust_cases(addresses, client):
    actual, expected = [run(address) for address in addresses]
    assert len(actual) == len(expected)
    for index, (a, e) in enumerate(zip(actual, expected)):
        assert a == e, (index, a, e)
    return len(actual)
