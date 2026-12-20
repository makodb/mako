#!/usr/bin/env python3
"""Differential single-member discovery, catalog and recovery tests."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from datetime import datetime
import hashlib
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time

from bson import Binary, Int64, ObjectId, Timestamp
from pymongo import MongoClient
from pymongo.errors import NotPrimaryError, OperationFailure

from integration import client, process, wait_ready
import replica_oplog
import command_discovery
import gated_commands_cases
import dbcheck
import server_features
import replica_clock
import replica_changes
import replica_concern
import replica_election
import exhaust_cases
import retry_writes
import transactions

SET = "mako-rs"


@contextmanager
def member(paths, binary, root, address, log, clock_options=False):
    if binary:
        args = [str(binary), "--bind", address]
    else:
        args = [paths["mongod"], "--bind_ip", "127.0.0.1", "--port", address.split(":")[1],
                "--nounixsocket"]
    args.extend(["--oplogSize", "1", "--oplogMinRetentionHours", "0.25"])
    if clock_options:
        for setting in ["periodicNoopIntervalSecs=1", "writePeriodicNoops=false",
                        "maxAcceptableLogicalClockDriftSecs=120"]:
            args.extend(["--setParameter", setting])
    with process([*args, "--replSet", SET, "--dbpath", str(root)], stdout=log, stderr=log) as child:
        wait_ready(address, child)
        with open(f"/proc/{child.pid}/exe", "rb") as f:
            digest = hashlib.file_digest(f, "sha256").hexdigest()
        with client(address) as connection:
            if not binary:
                assert connection.server_info()["version"] == "8.0.38"
            yield connection, digest


def error(db, command, code, address):
    try:
        reply = db.command(command)
    except (OperationFailure, NotPrimaryError) as exc:
        details = exc.details
        assert details["code"] == code, (command, details)
        return details["codeName"], details["errmsg"].replace(address, "<host>")
    raise AssertionError((command, reply))


def wait_primary(admin):
    end = time.monotonic() + 45
    while time.monotonic() < end:
        hello = admin.command("hello")
        if hello.get("isWritablePrimary"):
            return hello
        time.sleep(0.05)
    raise TimeoutError("no primary elected")


def initial(connection, address, check_local):
    admin = connection.admin
    results = []
    first = admin.command("hello")
    assert not first["isWritablePrimary"] and not first["secondary"]
    assert first["isreplicaset"] and "setName" not in first
    assert first["topologyVersion"]["counter"] == 0
    results.append(first["info"])
    results.append(error(admin, {"replSetResizeOplog": 1, "size": True}, 26, address))
    initial_bounds = admin.command({"serverStatus": 1, "oplog": 1, "none": 1})
    results.append(initial_bounds["oplog"])
    for name in ["replSetGetConfig", "replSetGetStatus", "replSetGetRBID", "replSetFreeze",
                 "replSetStepDown", "replSetAbortPrimaryCatchUp", "replSetStepUp", "replSetMaintenance"]:
        results.append(error(admin, {name: 1}, 94, address))
    for command, code in [({"find": "test"}, 13436),
                          ({"insert": "test", "documents": [{"_id": 1}]}, 10107)]:
        results.append(error(connection.discovery, command, code, address))
    one = {"_id": 0, "host": address}
    config = {"_id": SET, "members": [one]}
    invalid = [{"_id": "wrong"}, {"members": []}, {"members": 1}, {"members": [3]},
               {"_id": 1}, {"version": 0}, {"version": 2}, {"unknown": True},
               {"protocolVersion": 2}, {"configsvr": True}]
    invalid.extend({"members": [m]} for m in [
        {"_id": 0}, {"host": address}, {**one, "_id": -1}, {**one, "host": 1},
        {**one, "priority": 0}, {**one, "hidden": True}, {**one, "votes": 0},
        {**one, "votes": 2}, {**one, "buildIndexes": False}, {**one, "arbiterOnly": True},
        {**one, "bad": 1}])
    invalid.extend({"settings": {"getLastErrorModes": modes}} for modes in [
        1, [], {"abc": 1}, {"abc": {"region": "bogus"}}, {"abc": {"region": 0}},
        {"abc": {"region": -1}}, {"abc": {"unconfigured": 1}},
    ])
    for change in invalid:
        results.append(error(admin, {"replSetInitiate": {**config, **change}}, 93, address))
    if check_local:
        multiple = [one, {"_id": 1, "host": "localhost:27018"}]
        error(admin, {"replSetInitiate": {**config, "members": multiple}}, 115, address)
        # The deprecated write concern aborted a disposable 8.0.38 process.
        # Require a safe error here and keep it out of reference runs.
        options = {"getLastErrorDefaults": {"w": "majority", "wtimeout": 5}}
        error(admin, {"replSetInitiate": {**config, "settings": options}}, 20, address)
        error(admin, {"replSetGetConfig": 1}, 94, address)
    with ThreadPoolExecutor(max_workers=1) as pool:
        changed = pool.submit(admin.command, {"hello": 1, "topologyVersion": first["topologyVersion"],
                                               "maxAwaitTimeMS": 5000})
        assert admin.command({"replSetInitiate": config})["ok"]
        assert changed.result(timeout=8)["topologyVersion"]["counter"] > 0
    wait_primary(admin)
    results.append(error(admin, {"replSetInitiate": config}, 23, address))
    return results


def reconfigure(admin, address):
    end = time.monotonic() + 10
    while not admin.command({"replSetGetConfig": 1, "commitmentStatus": True})["commitmentStatus"]:
        assert time.monotonic() < end
        time.sleep(.05)
    config = admin.command("replSetGetConfig")["config"]
    failed = error(admin, {"replSetReconfig": config}, 103, address)
    prior = admin.command("hello")
    config["version"] += 1
    config["members"][0].update(priority=2.0, tags={"region": "local"})
    config["settings"]["getLastErrorModes"] = {"oneZone": {"region": 1}, "twoZones": {"region": 2}}
    assert admin.command({"replSetReconfig": config})["ok"]
    changed = admin.command({"hello": 1, "topologyVersion": prior["topologyVersion"],
                             "maxAwaitTimeMS": 100})
    assert changed["topologyVersion"]["counter"] > prior["topologyVersion"]["counter"]
    assert changed["setVersion"] == 2 and changed["tags"] == {"region": "local"}
    return [failed, changed["tags"]]


def discovery(connection, address, version):
    admin = connection.admin
    hello = wait_primary(admin)
    results = []
    for name in ["hello", "isMaster", "ismaster"]:
        primary = "isWritablePrimary" if name == "hello" else "ismaster"
        for extra in [{}, {"helloOk": True}]:
            response = admin.command({name: 1, **extra})
            assert response[primary] and not response["secondary"]
            assert response["hosts"] == [address]
            assert response["me"] == response["primary"] == address
            assert response["setName"] == SET and response["setVersion"] == version
            assert isinstance(response["electionId"], ObjectId)
            assert isinstance(response["topologyVersion"]["counter"], Int64)
            assert isinstance(response["topologyVersion"]["processId"], ObjectId)
            assert isinstance(response["lastWrite"]["opTime"]["ts"], Timestamp)
            assert isinstance(response["lastWrite"]["opTime"]["t"], Int64)
            assert isinstance(response["lastWrite"]["lastWriteDate"], datetime)
            assert isinstance(response["$clusterTime"]["clusterTime"], Timestamp)
            assert response["$clusterTime"]["clusterTime"] >= response["operationTime"]
            results.append(sorted(response))
    for command, code in [
        ({"hello": 1, "maxAwaitTimeMS": 5}, 31368),
        ({"hello": 1, "topologyVersion": {"processId": ObjectId(), "counter": Int64(-1)},
          "maxAwaitTimeMS": 2}, 31372),
        ({"hello": 1, "topologyVersion": hello["topologyVersion"]}, 31368),
        ({"hello": 1, "topologyVersion": "bad", "maxAwaitTimeMS": 5}, 14),
        ({"replSetFreeze": 1}, 95), ({"replSetMaintenance": True}, 95),
        ({"replSetSyncFrom": address}, 95), ({"replSetGetConfig": 1, "commitmentStatus": "bad"}, 14),
    ]:
        results.append(error(admin, command, code, address))
    config = admin.command("replSetGetConfig")["config"]
    member_doc, = config["members"]
    assert member_doc["host"] == address
    assert config == connection.local["system.replset"].find_one()
    assert type(config["protocolVersion"]) is Int64
    assert type(member_doc["secondaryDelaySecs"]) is Int64
    assert type(member_doc["priority"]) is float
    state = admin.command("replSetGetStatus")
    assert state["set"] == SET and state["myState"] == 1
    assert isinstance(state["term"], Int64)
    member_state, = state["members"]
    assert member_state["self"] and member_state["stateStr"] == "PRIMARY"
    assert member_state["name"] == address and member_state["state"] == 1
    results.extend([sorted(state), sorted(state["optimes"]), sorted(member_state)])
    assert admin.command("replSetGetRBID")["rbid"] == 1
    assert admin.command("replSetStepUp")["ok"]
    for options in [{}, {"inMemory": True}]:
        concerns = admin.command({"getDefaultRWConcern": 1, **options})
        results.append({k: v for k, v in concerns.items()
                        if k not in ["$clusterTime", "operationTime", "localUpdateWallClockTime",
                                     "updateOpTime", "updateWallClockTime"]})
    identity = config["settings"].pop("replicaSetId")
    assert isinstance(identity, ObjectId)
    member_doc["host"] = "<host>"
    config.pop("term")
    results.append(config)
    return results, (identity, state["term"], hello["topologyVersion"]["processId"], hello["electionId"])


def discovered(address):
    return MongoClient(f"mongodb://{address}/?replicaSet={SET}", retryWrites=False,
                       serverSelectionTimeoutMS=20_000, socketTimeoutMS=30_000)


def driver_checks(paths, address, cycle, node_script):
    with discovered(address) as connection:
        db = connection.discovery
        start = connection.admin.command("hello")["operationTime"]
        if cycle == "start":
            reply = db.command({"insert": "python", "documents": [{"_id": i, "n": i} for i in range(6)]})
            assert reply["opTime"]["ts"] > start
            assert reply["operationTime"] >= reply["opTime"]["ts"]
            assert db.python.update_one({"_id": 3}, {"$inc": {"n": 7}}).modified_count == 1
            assert db.python.delete_one({"_id": 2}).deleted_count == 1
        values = list(db.python.find().sort("_id").batch_size(2))
        assert [v["n"] for v in values] == [0, 1, 10, 4, 5], values
        assert connection.primary is not None
    node = subprocess.run([paths["node"], str(node_script), address, SET, cycle],
                          capture_output=True, text=True, timeout=45)
    assert node.returncode == 0, node.stderr
    return [values, json.loads(node.stdout)]


def run(paths, binary, log, directory, node_script):
    with socket.socket() as reservation:
        reservation.bind(("127.0.0.1", 0))
        address = f"127.0.0.1:{reservation.getsockname()[1]}"
    directory.mkdir()
    session_id = Binary(bytes.fromhex("6aff32ecf8554e4d98d4968323f50ee6"), 4)
    with member(paths, binary, directory, address, log) as (conn, digest):
        results = initial(conn, address, bool(binary))
        checks, before = discovery(conn, address, 1)
        results += checks
        results += command_discovery.compare(conn, "direct", binary is None)
        results += gated_commands_cases.topology(address)
        results += server_features.check(conn)
        results += replica_oplog.limits(conn)
        results += driver_checks(paths, address, "start", node_script)
        results += replica_oplog.check(conn, address)
        results += replica_oplog.ddl(conn)
        results += replica_oplog.differences(conn)
        results += dbcheck.check(conn, True)
        with discovered(address) as streams:
            results += replica_changes.check(streams)
            results += replica_changes.identifiers(streams)
            results += replica_changes.ddl(streams)
            results += replica_changes.transactions(streams)
            results += replica_changes.pipeline(streams)
            entries, saved = replica_changes.recovery(streams)
            results += entries
            results += replica_changes.validation(streams)
            results += replica_changes.image_options(streams)
            results += replica_changes.images(streams)
            results += replica_changes.split_events(streams)
        results += transactions.counters(conn, address)
        results += transactions.statements(conn, address)
        results += transactions.driver(address, SET)
        results += transactions.cursors(conn, address)
        results += transactions.snapshots(conn, address)
        results += transactions.recover(conn, address, False)
        results += retry_writes.driver(address, SET)
        results += retry_writes.ordinary(address, SET)
        results += retry_writes.concurrent(conn, address)
        results += retry_writes.recovery(conn, address, session_id, False)
        results += reconfigure(conn.admin, address)
        results += replica_concern.check(conn, address)
        results += replica_concern.defaults(conn, address)
        last = conn.admin.command("ping")["operationTime"]
        if binary:
            duplicate = conn.discovery.command({"insert": "python", "documents": [{"_id": 0}]})
            assert duplicate["writeErrors"][0]["code"] == 11000
            assert duplicate["operationTime"] == last
    with member(paths, binary, directory, address, log, clock_options=True) as (conn, new_digest):
        assert new_digest == digest
        checks, after = discovery(conn, address, 2)
        results += checks
        assert after[0] == before[0] and after[1] > before[1]
        assert after[2] != before[2] and after[3] > before[3]
        assert conn.admin.command("ping")["operationTime"] > last
        results += driver_checks(paths, address, "restart", node_script)
        results += retry_writes.recovery(conn, address, session_id, True)
        results += transactions.recover(conn, address, True)
        with discovered(address) as streams:
            results += replica_changes.recovery(streams, saved)
        results += replica_oplog.limits(conn, reopened=True)
        results += replica_oplog.check(conn, address, reopened=True)
        results += replica_concern.check(conn, address, reopened=True)
        results += replica_concern.defaults(conn, address, reopened=True)
        for handshake in ["hello", "isMaster"]:
            results += exhaust_cases.monitor(address, handshake, replica=True)
        results += exhaust_cases.election(address)
        results += replica_election.transitions(address, SET)
        results += replica_clock.check(address)
    return results, digest


def main():
    if not Path("/.dockerenv").exists() and not Path("/run/.containerenv").exists():
        raise RuntimeError("replica set tests require a container")
    target = Path(os.environ["CARGO_TARGET_DIR"])
    paths = json.loads((target / "mongo-tools/paths.json").read_text())
    result_dir = target / "mongodb-replica"
    result_dir.mkdir(exist_ok=True)
    record = result_dir / "result.json"
    record.unlink(missing_ok=True)
    with tempfile.TemporaryDirectory(prefix="replica-test-") as folder:
        root = Path(folder)
        (root / "node_modules").symlink_to(Path(paths["node_project"]) / "node_modules")
        script = root / "replica.mjs"
        script.write_bytes(Path(__file__).with_suffix(".mjs").read_bytes())
        with (result_dir / "reference.log").open("w") as log:
            expected, _ = run(paths, None, log, root / "reference", script)
        with (result_dir / "mako.log").open("w") as log:
            actual, digest = run(paths, target / "debug/mako-mongodb", log, root / "mako", script)
        assert len(actual) == len(expected)
        for i, (a, e) in enumerate(zip(actual, expected)):
            assert a == e, (i, a, e)
        summary = {"replica_comparisons": len(actual), "binary_sha256": digest,
                   "node_cycles": 2, "durable_restart": True}
        record.write_text(json.dumps(summary) + "\n")
        print(json.dumps(summary))


if __name__ == "__main__":
    main()
