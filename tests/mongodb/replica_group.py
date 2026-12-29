#!/usr/bin/env python3
"""Run a real three-process replica group with independent data directories."""
import argparse
from contextlib import ExitStack, contextmanager
import hashlib
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import tempfile
import time

from bson import Binary, BSON
from pymongo import MongoClient, ReadPreference
from pymongo.errors import AutoReconnect, OperationFailure
from pymongo.read_preferences import Secondary

from integration import client, process, wait_ready
from retry_writes import send
import dbcheck
import replica_changes
import replica_output
import replica_security
import retry_writes
import transactions

SET = "mako-group"


def addresses(count):
    with ExitStack() as stack:
        held = [stack.enter_context(socket.socket()) for _ in range(count)]
        for sock in held:
            sock.bind(("127.0.0.1", 0))
        return [f"127.0.0.1:{s.getsockname()[1]}" for s in held]


def poll(f, timeout=40):
    deadline = time.monotonic() + timeout
    last = None
    while time.monotonic() < deadline:
        try:
            result = f()
            if result:
                return result
        except AutoReconnect as exc:
            last = exc
        time.sleep(0.05)
    raise AssertionError(f"timed out waiting for {f}, last exception {last}")


class Cluster:
    def __init__(self, paths, binary, root, stack, log, secure=False):
        self.paths = paths
        self.binary = binary
        self.root = root
        self.log = log
        self.stack = stack
        self.children = {}
        self.digests = set()
        self.number = str(secrets.randbelow(2 ** 63 - 1) + 1)
        self.security = ["--auth"] if secure else []
        if secure and not binary:
            # The disposable mongod voters require an internal key. Mako's
            # loopback-only Raft transport is separate from client SCRAM.
            root.mkdir(parents=True, exist_ok=True)
            key = root / "cluster.key"
            with os.fdopen(os.open(key, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "w") as out:
                out.write(secrets.token_hex(54))
            self.security.extend(["--keyFile", str(key)])
        ports = addresses(6)
        self.hosts = ports[:3]
        self.mapping = ",".join(f"{h}@{p}" for h, p in zip(self.hosts, ports[3:]))

    def start(self, i, fresh=False):
        path = self.root / str(i)
        path.mkdir(parents=True, exist_ok=True)
        if self.binary:
            args = [str(self.binary), "--bind", self.hosts[i], "--makoRaftPeers", self.mapping]
            if fresh:
                args.extend(["--makoRaftBootstrap", self.number])
        else:
            args = [self.paths["mongod"], "--bind_ip", "127.0.0.1",
                    "--port", self.hosts[i].split(":")[1], "--nounixsocket",
                    "--wiredTigerCacheSizeGB", "0.25"]
        args.extend(["--replSet", SET, "--oplogSize", "64", "--dbpath", str(path)])
        args.extend(self.security)
        self.children[i] = self.stack.enter_context(process(args, stdout=self.log, stderr=self.log))

    def ready(self, i):
        child = self.children[i]
        wait_ready(self.hosts[i], child)
        with open(f"/proc/{child.pid}/exe", "rb") as executable:
            self.digests.add(hashlib.file_digest(executable, "sha256").hexdigest())
        if not self.binary:
            with client(self.hosts[i]) as connection:
                assert connection.server_info()["version"] == "8.0.38"

    def kill(self, i):
        child = self.children.pop(i)
        child.kill()
        child.wait(timeout=15)

    def connect(self):
        return MongoClient(",".join(self.hosts), replicaSet=SET, retryWrites=True,
                           heartbeatFrequencyMS=500, serverSelectionTimeoutMS=35000,
                           socketTimeoutMS=30000)

    def initiate(self):
        config = {"_id": SET, "members": [{"_id": i, "host": host} for i, host in enumerate(self.hosts)]}
        command = {"replSetInitiate": config, "$db": "admin"}
        # The Mako group elects a storage leader before initializing the MongoDB catalog.
        for host in self.hosts:
            reply = send(host, command)
            if reply.get("ok"):
                return
            assert self.binary and reply.get("code") == 10107, reply
        raise AssertionError("no primary accepted the configuration")

    def discovery(self):
        reports = [send(self.hosts[i], {"hello": 1, "$db": "admin"}) for i in self.children]
        if not all(set(h.get("hosts", [])) == set(self.hosts) and h.get("setName") == SET for h in reports):
            return None
        leaders = [h for h in reports if h["isWritablePrimary"]]
        if len(leaders) != 1 or sum(h["secondary"] for h in reports) != len(reports) - 1:
            return None
        host = leaders[0]["me"]
        if any(h.get("primary") != host for h in reports):
            return None
        return host

    def primary(self):
        return self.hosts.index(poll(self.discovery))

    def visible(self, collection, expected):
        for i in self.children:
            with client(self.hosts[i]) as direct:
                rows = direct.group.get_collection(collection, read_preference=ReadPreference.SECONDARY_PREFERRED)
                poll(lambda: list(rows.find().sort("_id")) == expected)


@contextmanager
def cluster(paths, binary, root, log, secure=False):
    with ExitStack() as stack:
        group = Cluster(paths, binary, root, stack, log, secure)
        for i in range(3):
            group.start(i, fresh=True)
        for i in range(3):
            group.ready(i)
        if binary and not secure:
            # The reference is unsafe before initial sync completes. Check
            # that each Mako process can build a private index before initiation.
            for host in group.hosts:
                for operation in [
                        {"insert": "early", "documents": [{"_id": 1, "v": 1}]},
                        {"createIndexes": "early", "indexes": [{"name": "v_1", "key": {"v": 1}}]},
                        {"drop": "early"}]:
                    reply = send(host, {**operation, "$db": "local"})
                    assert reply.get("ok") and not reply.get("writeErrors"), reply
        group.initiate()
        try:
            yield group
            assert len(group.digests) == 1
        finally:
            for child in group.children.values():
                child.terminate()


def topology(group, leader):
    def read(i):
        report = send(group.hosts[i], {"replSetGetStatus": 1, "$db": "admin"})
        assert report.get("ok"), report
        assert report["set"] == SET
        counts = tuple(report[k] for k in ("majorityVoteCount", "writeMajorityCount",
                                            "votingMembersCount", "writableVotingMembersCount"))
        assert counts == (2, 2, 3, 3)
        rows = report["members"]
        assert [(r["_id"], r["name"]) for r in rows] == list(enumerate(group.hosts))
        assert [r["_id"] for r in rows if r.get("self")] == [i]
        states = sorted((r["state"], r["stateStr"], r["health"]) for r in rows)
        if states != [(1, "PRIMARY", 1.0), (2, "SECONDARY", 1.0), (2, "SECONDARY", 1.0)]:
            return None
        if rows[leader]["state"] != 1 or report["myState"] != rows[i]["state"]:
            return None
        return counts, states

    results = []
    rejected = []
    identities = set()
    for i, address in enumerate(group.hosts):
        results.append(poll(lambda: read(i)))
        config = send(address, {"replSetGetConfig": 1, "$db": "admin"})["config"]
        identities.add(config["settings"]["replicaSetId"])
        assert [m["host"] for m in config["members"]] == group.hosts
        results.append([{k: v for k, v in m.items() if k != "host"} for m in config["members"]])
        if i != leader:
            failed = send(address, {"insert": "rows", "documents": [{"_id": 88}], "$db": "group"})
            assert failed["code"] == 10107, failed
            rejected.append((failed["code"], failed["codeName"]))
            rejected.extend(secondary_commands(address))
    assert len(identities) == 1
    return results + rejected, identities.pop()


def secondary_commands(address):
    commands = send(address, {"listCommands": 1, "$db": "admin"})["commands"]
    assert not commands["collMod"]["secondaryOk"]
    assert not commands["dbCheck"]["secondaryOk"]
    assert not commands["mapReduce"]["secondaryOk"] and commands["mapReduce"]["secondaryOverrideOk"]
    results = []
    for preference in [{}, {"$readPreference": {"mode": "secondaryPreferred"}}]:
        for query in [{"collMod": "rows"}, {"collMod": "rows", "help": True},
                      {"dbCheck": "rows"}, {"dbCheck": "rows", "help": True}, {"dbCheck": "absent", "unknown": True}] + [
                {key: "rows", "map": "function () { emit(this._id, 1); }",
                 "reduce": "function (k, v) { return Array.sum(v); }", "out": {"inline": 1}}
                for key in ["mapReduce", "mapreduce"]]:
            reply = send(address, {**query, **preference, "$db": "group"})
            if "collMod" in query or "dbCheck" in query:
                assert (reply.get("help") if query.get("help") else reply.get("code") == 10107), reply
            elif preference:
                assert reply["ok"] and "results" in reply
            else:
                assert reply["code"] == 13435, reply
            results.append((reply["ok"], reply.get("help"), reply.get("code"), reply.get("results")))
    return results


def node(group, script, leader, cycle):
    seed = group.hosts[(leader + 1) % 3]
    result = subprocess.run([group.paths["node"], str(script), seed, SET, cycle, ",".join(group.hosts)],
                            capture_output=True, text=True, timeout=60)
    assert result.returncode == 0, (result.stderr, result.stdout)
    return json.loads(result.stdout)


def concern(group, leader, w, code=None):
    wc = {"w": w, "wtimeout": 250 if code == 64 else 15000}
    reply = send(group.hosts[leader], {"insert": "ack", "documents": [{"n": str(w)}],
                                      "writeConcern": wc, "$db": "group"})
    assert reply.get("n") == 1, reply
    error = reply.get("writeConcernError", {})
    assert error.get("code") == code, reply
    return w, reply["n"], error


def member_local(group, restart=False):
    from bson import Timestamp
    group.primary()
    checks = []
    for i, host in enumerate(group.hosts):
        if not group.binary and not restart:
            # An 8.0.38 initial-sync member can abort in the index coordinator
            # if asked for a local build before FCV initialization.
            query = {"getParameter": 1, "featureCompatibilityVersion": 1, "$db": "admin"}
            poll(lambda: send(host, query).get("featureCompatibilityVersion", {}).get("version") == "8.0")

        def run(command):
            reply = send(host, {**command, "$db": "local"})
            assert reply.get("ok") and not reply.get("writeErrors"), reply
            return reply

        rows = [{"_id": k, "member": i} for k in (1, 2)]
        if not restart:
            run({"create": "node_notes"})
            result = run({"insert": "node_notes", "documents": rows, "writeConcern": {"w": "majority"}})
            assert result["opTime"] == Timestamp(0, 0) and "writeConcernError" not in result
            checks.append(result["n"])
            run({"createIndexes": "node_notes", "indexes": [{"name": "tag", "key": {"member": 1}}]})
            update = run({"update": "node_notes", "updates": [{"q": {"_id": 1}, "u": {"$inc": {"visits": 1}}}]})
            checks.append(update["nModified"])
        rows[0]["visits"] = 1
        query = {"find": "node_notes", "sort": {"_id": 1}, "hint": "tag", "batchSize": 1}
        cursor = run(query)["cursor"]
        assert cursor["id"] and cursor["firstBatch"] == rows[:1], (i, cursor)
        more = run({"getMore": cursor["id"], "collection": "node_notes"})["cursor"]
        found = cursor["firstBatch"] + more["nextBatch"]
        assert found == rows, (i, found)
        checks += [found, run({"count": "node_notes"})["n"]]
        with client(host) as connection:
            names = {"node_notes", "oplog.rs", "system.replset"}
            records = connection.local.list_collections(
                filter={"name": {"$in": sorted(names)}}, nameOnly=True, cursor={"batchSize": 1})
            listed = sorted(row["name"] for row in records)
            assert set(listed) == names, listed
            checks.append(listed)
        checks.append(run({"count": "oplog.rs", "query": {"ns": "local.node_notes"}})["n"])
        if restart:
            # A legal 16 MiB insert plus its replication envelope exceeds
            # the ordinary storage limit. Exercise both scan and projection.
            query = {"find": "oplog.rs", "filter": {"ns": "group.max_document", "op": "i"},
                     "projection": {"o._id": 1}}
            entries = run(query)["cursor"]["firstBatch"]
            assert entries == [{"o": {"_id": k}} for k in (1, 3)], entries
            checks.append(entries)
        else:
            # Local writes do not wait for replication. Flush the private
            # records before deliberately killing a member without shutdown.
            result = send(host, {"fsync": 1, "$db": "admin"})
            assert result.get("ok"), result
    return checks


def local_metadata(group):
    from bson import Timestamp
    checks = []
    for i, host in enumerate(group.hosts):
        def issue(command, code=None):
            result = send(host, {**command, "$db": "local"})
            assert result.get("code") == code, result
            return result

        for key in ["dataSize", "datasize"]:
            size = issue({key: "local.node_notes"})
            assert size["numObjects"] == 2
            checks.append([size[k] for k in ("numObjects", "size", "estimate")])
        digest = issue({"dbHash": 1})
        assert digest["collections"] == digest["uuids"] == {}
        checks.append(digest["md5"])
        before = issue({"dbStats": 1})
        issue({"create": "local_stat"})
        issue({"insert": "local_stat", "documents": [{"_id": i}]})
        after = issue({"dbStats": 1})
        assert after["objects"] > before["objects"]
        changes = [after[key] - before[key] for key in ("collections", "indexes")]
        assert changes == [1, 1], changes
        checks.append(changes)
        checks.append(issue({"dropDatabase": 1}, 20)["errmsg"])
        checks.append(issue({"aggregate": "local_stat", "pipeline": [{"$changeStream": {}}], "cursor": {}}, 73)["errmsg"])

        def initial():
            result = send(host, {"find": "local_stat", "$db": "local", "readConcern": {"level": "snapshot"}})
            if result.get("code") == 246:
                return None  # Initial sync can finish before a commit point is available.
            assert result.get("ok"), result
            return result["cursor"]

        cursor = poll(initial)
        at = cursor["atClusterTime"]
        assert isinstance(at, Timestamp)
        checks.append(cursor["firstBatch"])
        issue({"insert": "local_stat", "documents": [{"_id": i + 5}]})
        concern = {"level": "snapshot", "atClusterTime": at}
        reply = issue({"find": "local_stat", "sort": {"_id": 1}, "readConcern": concern})["cursor"]
        # Untimestamped private writes are visible even at the old cluster time.
        assert reply["atClusterTime"] == at and len(reply["firstBatch"]) == 2, reply
        checks.append(reply["firstBatch"])
        checks.append(issue({"count": "local_stat", "readConcern": {"level": "snapshot"}}, 72)["code"])
        checks.append(issue({"distinct": "local_stat", "key": "_id", "readConcern": concern})["atClusterTime"] == at)
        issue({"drop": "local_stat"})
    return checks


def voter_expiration(group):
    from datetime import datetime

    primary = group.primary()
    old = datetime(2000, 1, 1)
    future = datetime(2099, 1, 1)
    checks = []

    def issue(i, db, command):
        result = send(group.hosts[i], {**command, "$db": db})
        assert result["ok"] and not result.get("writeErrors"), result
        return result

    def parameter(i, name, value):
        return issue(i, "admin", {"setParameter": 1, name: value})["was"]

    def prepare(i, db):
        docs = [{"_id": 1, "at": old, "owner": i}, {"_id": 2, "at": future, "owner": i}]
        issue(i, db, {"insert": "expiry", "documents": docs})
        issue(i, db, {"createIndexes": "expiry", "indexes": [
            {"name": "expire", "key": {"at": 1}, "expireAfterSeconds": 1}]})
        return docs

    def remaining(i):
        result = issue(i, "local", {"find": "expiry", "sort": {"_id": 1}})
        return result["cursor"]["firstBatch"]

    with ExitStack() as stack:
        private = []
        for i in range(3):
            for name, value in [("ttlMonitorEnabled", False), ("ttlMonitorSleepSecs", 1)]:
                prior = parameter(i, name, value)
                stack.callback(parameter, i, name, prior)
            private.append(prepare(i, "local"))
        shared = prepare(primary, "group")
        group.visible("expiry", shared)
        # Secondaries can expire their private rows while the primary is paused.
        for i in range(3):
            if i != primary:
                parameter(i, "ttlMonitorEnabled", True)
        for i in range(3):
            if i != primary:
                poll(lambda: remaining(i) == private[i][1:])
        assert remaining(primary) == private[primary]
        group.visible("expiry", shared)
        parameter(primary, "ttlMonitorEnabled", True)
        poll(lambda: remaining(primary) == private[primary][1:])
        group.visible("expiry", shared[1:])
        for i in range(3):
            rows = remaining(i)
            assert rows == private[i][1:]
            checks.append(rows)
            for namespace, expected in [("local.expiry", 0), ("group.expiry", 1)]:
                deleted = issue(i, "local", {"count": "oplog.rs", "query": {"op": "d", "ns": namespace}})
                assert deleted["n"] == expected, deleted
                checks.append(deleted["n"])
            issue(i, "local", {"drop": "expiry"})
        issue(primary, "group", {"drop": "expiry"})
    return checks


def backup_locks(group):
    primary = group.primary()
    first, other = [i for i in range(3) if i != primary]
    checks = []
    rows = []

    def issue(i, command, db="admin", error=None):
        reply = send(group.hosts[i], {**command, "$db": db})
        assert reply.get("code") == error, reply
        return reply

    @contextmanager
    def hold(i, depth):
        lock = issue(i, {"fsync": 1, "lock": True})
        try:
            assert lock["lockCount"] == depth, lock
            checks.append(lock["lockCount"])
            yield
        finally:
            unlock = issue(i, {"fsyncUnlock": 1})
            assert unlock["lockCount"] == depth - 1, unlock
            checks.append(unlock["lockCount"])

    def insert(w, timed_out):
        rows.append({"_id": len(rows)})
        command = {"insert": "backup", "documents": rows[-1:],
                   "writeConcern": {"w": w, "wtimeout": 250 if timed_out else 15000}}
        reply = issue(primary, command, "group")
        concern = reply.get("writeConcernError", {})
        assert reply.get("n") == 1 and concern.get("code") == (64 if timed_out else None), reply
        checks.append((reply["n"], concern))

    def count(i, expected):
        reply = issue(i, {"count": "backup", "$readPreference": {"mode": "secondaryPreferred"},
                          "maxTimeMS": 2000}, "group")
        assert reply["n"] == expected, reply
        checks.append(reply["n"])

    def blocked(i, db, w):
        command = {"insert": "backup", "documents": [{"_id": "blocked"}], "maxTimeMS": 150}
        if w:
            command["writeConcern"] = {"w": w, "wtimeout": 500}
        reply = issue(i, command, db, 50)
        checks.append((reply["code"], reply["errmsg"], reply.get("writeConcernError")))

    insert(3, False)
    group.visible("backup", rows)
    with hold(first, 1):
        with hold(first, 2):
            insert(3, True)
            count(first, 1)
            count(other, 2)
            blocked(first, "local", None)
        count(first, 1)
        with hold(other, 1):
            for w in (1, 2, "majority", 3):
                insert(w, w != 1)
            count(first, 1)
            count(other, 2)
            count(primary, len(rows))
    group.visible("backup", rows)
    with hold(primary, 1):
        for w in (None, 1, 2, "majority", 3):
            blocked(primary, "group", w)
        count(primary, len(rows))
    insert(3, False)
    group.visible("backup", rows)
    return checks


def mixed_writes(group):
    primary = group.primary()
    address = group.hosts[primary]

    def issue(db, command, error=None):
        reply = send(address, {**command, "$db": db})
        assert reply.get("code") == error, reply
        return reply

    rows = [{"_id": 1, "v": 1}, {"_id": 2, "v": 2}]
    inserted = issue("admin", {"bulkWrite": 1, "ordered": True,
                                "nsInfo": [{"ns": "group.shared"}, {"ns": "local.private_rows"}],
                                "ops": [{"insert": 1, "document": rows[0]},
                                        {"insert": 0, "document": rows[0]},
                                        {"insert": 1, "document": rows[1]},
                                        {"update": 1, "filter": {"_id": 2},
                                         "updateMods": {"$inc": {"v": 1}}}]})
    assert inserted["nErrors"] == 0 and inserted["nInserted"] == 3 and inserted["nModified"] == 1, inserted
    checks = [inserted["cursor"]["firstBatch"]]
    group.visible("shared", rows[:1])
    rows[1]["v"] = 3
    for i, host in enumerate(group.hosts):
        reply = send(host, {"find": "private_rows", "sort": {"_id": 1}, "$db": "local"})
        found = reply["cursor"]["firstBatch"]
        assert found == (rows if i == primary else []), reply
    for stage, destination in [("$out", "extracted"), ("$merge", "merged")]:
        target = {"db": "group", "coll": destination}
        out = {stage: target if stage == "$out" else {"into": target}}
        result = issue("local", {"aggregate": "private_rows", "pipeline": [out], "cursor": {}})
        assert result["cursor"]["firstBatch"] == []
        group.visible(destination, rows)
        checks.append(result["ok"])
    checks.append(issue("admin", {"renameCollection": "local.private_rows", "to": "group.dest"}, 20)["code"])
    checks.append(issue("admin", {"renameCollection": "group.shared", "to": "local.dest"}, 20)["code"])
    result = issue("admin", {"renameCollection": "local.private_rows", "to": "local.private_renamed"})
    checks.append(result["ok"])
    issue("local", {"drop": "private_renamed"})
    return checks


def boundary(group, connection):
    rows = connection.group.max_document
    row = {"_id": 1, "payload": b""}
    limit = 16 * 1024 * 1024
    row["payload"] = b"x" * (limit - len(BSON.encode(row)))
    assert len(BSON.encode(row)) == limit
    assert rows.insert_one(row).inserted_id == 1
    group.visible("max_document", [row])
    oversized = {"_id": 2, "payload": row["payload"] + b"!"}
    try:
        rows.insert_one(oversized)
    except OperationFailure as exc:
        assert exc.code == 10334
        error = exc.details["errmsg"]
    else:
        raise AssertionError("server accepted a document over 16 MiB")
    assert rows.count_documents({}) == 1
    return [len(row["payload"]), error]


def read_concern(group):
    from concurrent.futures import ThreadPoolExecutor
    from bson import Timestamp

    leader = group.primary()
    primary = group.hosts[leader]
    secondary = group.hosts[(leader + 1) % len(group.hosts)]

    def write(key):
        reply = send(primary, {"insert": "consistent", "documents": [{"_id": key}],
                              "writeConcern": {"w": 3, "wtimeout": 8000}, "$db": "group"})
        assert reply["n"] == 1 and "writeConcernError" not in reply, reply
        return reply

    def ask(host, concern, code=None, timeout=4000, **metadata):
        request = {"find": "consistent", "sort": {"_id": 1}, "$db": "group", "maxTimeMS": timeout,
                   "$readPreference": {"mode": "secondaryPreferred"}, "readConcern": concern, **metadata}
        reply = send(host, request)
        if code:
            assert reply.get("code") == code, reply
            return code, reply["codeName"]
        assert reply["ok"], reply
        return [row["_id"] for row in reply["cursor"]["firstBatch"]]

    first = write(1)
    stamp = first["operationTime"]
    term = first["opTime"]["t"]
    future = Timestamp(stamp.time + 60, 1)
    results = []
    for host in [primary, secondary]:
        results.append(ask(host, {"level": "linearizable"}, None if host == primary else 10107))
        results.append(ask(host, {"level": "linearizable", "afterOpTime": first["opTime"]}, 9))
        results.append(ask(host, {"level": "majority", "afterClusterTime": stamp}))
        results.append(ask(host, {"afterOpTime": {"ts": stamp, "t": term}}))
        results.append(ask(host, {"afterOpTime": {"ts": future, "t": term - 1}}))
        for op in [{"ts": future}, {"ts": future, "t": term}, {"ts": stamp, "t": term + 100}]:
            results.append(ask(host, {"afterOpTime": op}, 50, timeout=150))
        results.append(ask(host, {"level": "majority", "afterClusterTime": future}, 72))
        results.append(ask(host, {"level": "snapshot", "atClusterTime": future}, 72))

    # Leave a read waiting on an applied position, then advance it by writing.
    before = write(2)["operationTime"]
    target = Timestamp(before.time, before.inc + 1)
    with ThreadPoolExecutor(max_workers=1) as pool:
        pending = pool.submit(ask, secondary, {"level": "majority", "afterOpTime": {"ts": target}})
        time.sleep(.08)
        write(3)
        rows = pending.result()
        assert rows in [[1, 2], [1, 2, 3]], rows
        results.append(rows[:2])
    with group.connect() as conn, conn.start_session(causal_consistency=True) as session:
        table = conn.group.consistent
        table.insert_one({"_id": 4}, session=session)
        for _ in range(3):
            row = table.with_options(read_preference=Secondary()).find_one({"_id": 4}, session=session)
            assert row == {"_id": 4}, row
            results.append(row)
    return results


def history(group):
    leader = group.primary()
    hosts = group.hosts
    primary = hosts[leader]
    stamps = []
    key = "historical"
    for n in range(12):
        reply = send(primary, {"insert": key, "documents": [{"_id": n}],
                               "writeConcern": {"w": 3, "wtimeout": 10000}, "$db": "group"})
        assert reply["n"] == 1 and "writeConcernError" not in reply, reply
        stamps.append(reply["operationTime"])
    results = []
    def inspect(i, host):
        for n in (0, 3, 6, 10, 11):
            stamp = stamps[n]
            query = {"find": key, "$db": "group", "sort": {"_id": 1},
                     "readConcern": {"level": "snapshot", "atClusterTime": stamp},
                     "$readPreference": {"mode": "secondaryPreferred"}}
            reply = send(host, query)
            assert "cursor" in reply, (i, n, reply)
            cursor = reply["cursor"]
            assert cursor["atClusterTime"] == stamp
            seen = [v["_id"] for v in cursor["firstBatch"]]
            assert seen == list(range(n + 1)), (i, n, seen)
            results.append(seen)
    for i, host in enumerate(hosts):
        inspect(i, host)
    # Keep the same timestamp and pinned view through later writes.
    for host in hosts:
        reply = send(host, {"find": key, "$db": "group", "sort": {"_id": 1}, "batchSize": 2,
                            "readConcern": {"level": "snapshot", "atClusterTime": stamps[3]},
                            "$readPreference": {"mode": "secondaryPreferred"}})
        cid = reply["cursor"]["id"]
        assert cid and reply["cursor"]["firstBatch"] == [{"_id": 0}, {"_id": 1}]
        more = send(host, {"getMore": cid, "collection": key, "$db": "group",
                           "$readPreference": {"mode": "secondaryPreferred"}})
        assert more.get("cursor", {}).get("nextBatch") == [{"_id": 2}, {"_id": 3}], more
        results.append(more["cursor"]["nextBatch"])
    results += manual_elections(group)
    for i, host in enumerate(hosts):
        inspect(i, host)
    return results


def manual_elections(group):
    leader = group.primary()
    held, eligible = [i for i in group.children if i != leader]
    checks = []

    def control(i, command, expect=None):
        reply = send(group.hosts[i], {**command, "$db": "admin"})
        assert reply.get("code") == expect and bool(reply["ok"]) == (expect is None), reply
        checks.append({key: reply[key] for key in ("ok", "code", "codeName", "errmsg", "info", "myState")
                       if key in reply})
        return reply

    control(leader, {"replSetStepUp": 1})
    control(held, {"replSetMaintenance": True})
    control(held, {"replSetMaintenance": True})
    assert control(held, {"replSetGetStatus": 1})["myState"] == 3
    control(held, {"replSetStepUp": 1}, 125)
    control(held, {"replSetMaintenance": False})
    assert control(held, {"replSetGetStatus": 1})["myState"] == 3
    control(held, {"replSetMaintenance": False})
    control(held, {"replSetFreeze": 90})
    control(held, {"replSetStepUp": 1}, 125)
    with group.connect() as conn:
        conn.group.elections.insert_one({"_id": 1})
        group.visible("elections", [{"_id": 1}])
        control(leader, {"replSetStepDown": 60, "secondaryCatchUpPeriodSecs": 6})
        assert group.primary() == eligible
        control(leader, {"replSetStepUp": 1}, 125)
        control(leader, {"replSetFreeze": 0})
        control(held, {"replSetFreeze": 0})
        conn.group.elections.insert_one({"_id": 2})
        group.visible("elections", [{"_id": 1}, {"_id": 2}])
        control(leader, {"replSetStepUp": 1})
        assert group.primary() == leader
    return checks


def tags(group):
    primary = group.primary()
    address = group.hosts[primary]
    config = send(address, {"replSetGetConfig": 1, "$db": "admin"})["config"]
    for index, member in enumerate(config["members"]):
        tags = {"dc": "east" if index == primary else "west", "rack": str(index)}
        if index != primary:
            tags["region"] = "cold"
        member["tags"] = tags
    config["version"] += 1
    config["settings"]["getLastErrorModes"] = {
        "dcPair": {"dc": 2}, "allRacks": {"rack": 3}, "impossible": {"dc": 3}, "remote": {"region": 1}}
    result = send(address, {"replSetReconfig": config, "$db": "admin"})
    assert result["ok"], result
    for i, host in enumerate(group.hosts):
        expected = config["members"][i]["tags"]
        poll(lambda: send(host, {"hello": 1, "$db": "admin"}).get("tags") == expected)
    with group.connect() as conn:
        for i in group.children:
            if i != primary:
                preference = Secondary(tag_sets=[{"rack": str(i)}])
                actual = conn.admin.command("hello", read_preference=preference)
                assert actual["me"] == group.hosts[i] and actual["secondary"]
    return [concern(group, primary, w, code) for w, code in [
        ("dcPair", None), ("allRacks", None), ("remote", None), ("impossible", 100),
        ({"dc": 2}, None), ({"dc": 3}, 100), ({"region": 1}, None), ({"missing": 1}, 4)]]


def minority(group):
    leader = group.primary()
    address = group.hosts[leader]
    offline = [i for i in group.children if i != leader]
    group.kill(offline[0])
    partial = [concern(group, leader, 'dcPair'), concern(group, leader, 'allRacks', 64),
               concern(group, leader, {'rack': 3}, 64)]
    group.kill(offline[1])
    poll(lambda: not send(address, {"hello": 1, "$db": "admin"})["isWritablePrimary"])
    denied = send(address, {"insert": "rows", "documents": [{"_id": 2}], "$db": "group"})
    assert denied["code"] == 10107, denied
    for i in offline:
        group.start(i)
    for i in offline:
        group.ready(i)
    elected = group.primary()
    # A rejected write must not become visible when the group is healthy.
    ack = concern(group, elected, 3)
    group.visible("rows", [{"_id": 1, "n": 1}])
    return partial + [denied["code"], ack]


def run(group, script):
    sid = Binary(bytes.fromhex("16ff32ecf8554e4d98d4968323f50ee6"), 4)
    leader = group.primary()
    checks, identity = topology(group, leader)
    primary = group.hosts[leader]
    with group.connect() as conn:
        hello = conn.admin.command("hello")
        assert hello["me"] == primary
        assert conn.group.rows.insert_one({"_id": 1, "n": 0}).acknowledged
        group.visible("rows", [{"_id": 1, "n": 0}])
        checks += [concern(group, leader, 3), concern(group, leader, 4, 100),
                   concern(group, leader, "missing", 79)]
        checks.append(node(group, script, leader, "start"))
        checks += replica_output.run(group, leader, poll)
        checks += dbcheck.voters(group, conn, client)
        checks += member_local(group)
        checks += local_metadata(group)
        checks += voter_expiration(group)
        checks += backup_locks(group)
        checks += mixed_writes(group)
        checks += boundary(group, conn)
        checks += retry_writes.recovery(conn, primary, sid, False)
        checks += transactions.recover(conn, primary, False)
        events, token = replica_changes.recovery(conn)
        checks += events

        group.kill(leader)
        promoted = group.primary()
        assert promoted != leader
        primary = group.hosts[promoted]
        after = conn.admin.command("hello")
        assert after["me"] == primary and after["electionId"] > hello["electionId"]
        assert after["lastWrite"]["opTime"]["t"] > hello["lastWrite"]["opTime"]["t"]
        result = conn.group.rows.update_one({"_id": 1}, {"$inc": {"n": 1}})
        assert result.modified_count == 1
        checks.append(result.modified_count)
        checks += [concern(group, promoted, 2), concern(group, promoted, "majority"),
                   concern(group, promoted, 3, 64)]
        assert conn.group.ack.count_documents({}) == 6
        checks += retry_writes.recovery(conn, primary, sid, True)
        checks += transactions.recover(conn, primary, True)
        checks += replica_changes.recovery(conn, token)

        # Send another complete 16 MiB change while the old leader is down.
        # On Mako the two change sets with their own oplog records exceed
        # the automatic log checkpoint threshold. Wait for both survivors
        # to compact, then write a suffix the restored voter must also apply.
        payload = b"y" * (16 * 1024 * 1024 - len(BSON.encode({"_id": 3, "payload": b""})))
        assert conn.group.max_document.insert_one({"_id": 3, "payload": payload}).inserted_id == 3
        if group.binary:
            for peer in group.children:
                images = group.root / str(peer) / "raft" / "images"
                poll(lambda: any(images.glob("*.img")))
        conn.group.restored.insert_one({"_id": "after cut"})
        group.start(leader)
        group.ready(leader)
        current = group.primary()
        group.visible("restored", [{"_id": "after cut"}])
        group.visible("copied", [{"_id": i, "v": i * 3} for i in range(137)])
        with client(group.hosts[leader]) as rejoined:
            table = rejoined.group.get_collection("max_document", read_preference=ReadPreference.SECONDARY_PREFERRED)
            restored_row = table.find_one({"_id": 3})
            assert restored_row["payload"] == payload
            checks.append(len(BSON.encode(restored_row)))
        if group.binary:
            assert "install-" in (group.root / str(leader) / "CURRENT").read_text()
        checks.append(conn.group.max_document.count_documents({}))
        checks += member_local(group, restart=True)
        checks += dbcheck.voters(group, conn, client, reopened=True)
        checks += dbcheck.controls(group, conn, client, poll)
        more, restored = topology(group, current)
        assert restored == identity
        checks += more
        group.visible("rows", [{"_id": 1, "n": 1}])
        assert len(BSON.encode(conn.group.max_document.find_one())) == 16 * 1024 * 1024
        checks.append(node(group, script, current, "restart"))
        checks.append(concern(group, current, 3))
        checks.append(list(conn.group.rows.find()))
    checks += read_concern(group)
    checks += history(group)
    checks += tags(group)
    checks += minority(group)
    return checks


def main():
    if not Path("/.dockerenv").exists() and not Path("/run/.containerenv").exists():
        raise RuntimeError("replica set tests require a container")
    parser = argparse.ArgumentParser()
    parser.add_argument("--auth-only", action="store_true", help="run just the authenticated voter tests")
    args = parser.parse_args()
    target = Path(os.environ["CARGO_TARGET_DIR"])
    paths = json.loads((target / "mongo-tools/paths.json").read_text())
    results = target / "mongodb-replica-group"
    results.mkdir(exist_ok=True)
    record = results / ("auth-result.json" if args.auth_only else "result.json")
    record.unlink(missing_ok=True)
    with tempfile.TemporaryDirectory(prefix="replica-group-") as folder:
        root = Path(folder)
        (root / "node_modules").symlink_to(Path(paths["node_project"]) / "node_modules")
        digests = set()
        counts = []
        for secure in ([True] if args.auth_only else [False, True]):
            script = root / ("replica_security.mjs" if secure else "replica.mjs")
            script.write_bytes(Path(__file__).with_name(script.name).read_bytes())
            outcomes = []
            for name, binary in [("reference", None), ("mako", target / "debug/mako-mongodb")]:
                profile = name + ("-auth" if secure else "")
                with (results / (profile + ".log")).open("w") as log:
                    with cluster(paths, binary, root / profile, log, secure) as group:
                        checks = replica_security.run(group, SET, script) if secure else run(group, script)
                        outcomes.append(checks)
                        if binary:
                            digests.update(group.digests)
            expected, actual = outcomes
            assert len(expected) == len(actual)
            for i, (a, e) in enumerate(zip(actual, expected)):
                assert a == e, (script.name, i, a, e)
            counts.append(len(actual))
        digest, = digests
        summary = {"group_comparisons": sum(counts), "binary_sha256": digest, "members": 3,
                   "auth_comparisons": counts[-1], "node_cycles": 1 if args.auth_only else 3,
                   "failover": True, "rejoined": True}
        record.write_text(json.dumps(summary) + "\n")
        print(json.dumps(summary))


if __name__ == "__main__":
    main()
