"""Run pinned MongoDB tests against an owned, disposable three-voter Mako group."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import resource
import shlex
import signal
import sys
import tempfile
import time
import traceback

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE.parent / "contract"), str(HERE.parents[2] / "spec/mongodb/8.0")]

import contract_export
from mongo80 import replica, voters
import pool_target
import run
import rust_runner
import server_cases
import shell_client
import sources
import targets
import upstream_driver
import voter_target


TRANSACTIONS = "transactions/unified/retryable-writes.json"
RETRY = "retryable_writes/unified/insertOne.json"
MARKER = {"_id": "after-election", "committed": True}


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def bootstrap(group):
    plans = [voters.bootstrap(), voters.replicated()]
    hashes = contract_export.verify((None, p, ()) for p in plans)
    result = run.empty_counts()
    run.execute("durable", plans, group, result, None)
    require(not result["failures"] and result["passedHistories"] == len(plans)
            and result["passedSteps"] == sum(len(p.steps) for p in plans),
            f"voter bootstrap or write concern w=3 failed: {result['failures']}")
    return {"steps": result["passedSteps"], "historySHA256": hashes}


def direct_readback(group, stage, expected, *, indexes=False):
    """Verify the published outcome through each member's own client listener."""
    from pymongo import MongoClient, ReadPreference
    from pymongo.errors import AutoReconnect

    roles = {}
    for i in sorted(group.nodes):
        address = group.addresses[i]
        with MongoClient(address, directConnection=True, read_preference=ReadPreference.SECONDARY_PREFERRED,
                         serverSelectionTimeoutMS=3000, socketTimeoutMS=5000) as member:
            deadline = time.monotonic() + 30
            while True:
                try:
                    greeting = member.admin.command("hello")
                    ready = greeting.get("isWritablePrimary") or greeting.get("secondary")
                    if ready and all(list(member[db][coll].find().sort("_id")) == rows
                                     for (db, coll), rows in expected.items()):
                        break
                except AutoReconnect:
                    pass
                require(time.monotonic() < deadline, f"{stage}: member {i} did not converge")
                time.sleep(0.1)
            require(greeting["me"] == address and greeting["setName"] == replica.SET_NAME
                    and set(greeting["hosts"]) == set(group.addresses), f"unexpected member {i}")
            roles[i] = "primary" if greeting["isWritablePrimary"] else "secondary"
            if indexes:
                names = {idx["name"] for idx in member.test.index_arr1.list_indexes()}
                require(names == {"_id_", "a_1_b.x_1", "a_1_b.a_1_b.c_1"}, f"{stage}: missing indexes on {i}")
    primary, = [i for i, role in roles.items() if role == "primary"]
    print(f"{stage} readback on {sorted(roles)}, primary {primary}", flush=True)
    return {"stage": stage, "primary": primary, "verifiedMembers": sorted(roles),
            "checkedIndexes": indexes, "namespaces": [f"{db}.{coll}" for db, coll in expected]}


def new_primary(client, group, old):
    from pymongo.errors import AutoReconnect

    deadline = time.monotonic() + 40
    while time.monotonic() < deadline:
        try:
            hello = client.admin.command("hello")
            if hello["isWritablePrimary"] and hello["me"] != group.addresses[old]:
                return group.addresses.index(hello["me"])
        except AutoReconnect:
            pass
        time.sleep(0.1)
    raise RuntimeError("surviving voters did not elect a new primary")


def wait_for_index(client, task):
    """Observe the first build in the catalog while its creator is still waiting."""
    from pymongo.errors import OperationFailure

    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        if task.done():
            task.result()
            raise RuntimeError("index build completed before voter recovery")
        try:
            indexes = client.test.command("listIndexes", "index_arr1")["cursor"]["firstBatch"]
            if {index["name"] for index in indexes} == {"_id_", "a_1_b.x_1"}:
                active = client.admin.command({"currentOp": 1, "active": True})["inprog"]
                for operation in active:
                    command = operation.get("command", {})
                    if (operation.get("ns") == "test.index_arr1" and command.get("createIndexes") == "index_arr1"
                            and [i["name"] for i in command["indexes"]] == ["a_1_b.x_1"]):
                        require(not task.done(), "index script ended during observation")
                        return
        except OperationFailure as error:
            if error.code != 26:  # The script has not created its collection yet.
                raise
        time.sleep(0.1)
    raise RuntimeError("pending index build was not observed")


def rust_repeat(tools, path, seeds, *, first=False):
    file, = [f for f in tools[-1] if f["path"] == path and f["reason"] is None]
    rows = rust_runner.invoke(tools, file, seeds, 0 if first else None)
    require(len(rows) == (1 if first else len(file["cases"])) and
            all(row["status"] == "passed" for row in rows), f"Rust repeat failed {path}: {rows}")
    return {"path": path, "cases": rows}


def exercise(group, tools, report, rust=None):
    from pymongo import MongoClient, WriteConcern

    driver, source, shell, paths = tools
    uri = f"mongodb://{','.join(group.addresses)}/?replicaSet={replica.SET_NAME}"
    report["bootstrap"] = bootstrap(group)
    with MongoClient(uri, heartbeatFrequencyMS=500, serverSelectionTimeoutMS=10000,
                     socketTimeoutMS=15000) as client:
        hello = client.admin.command("hello")
        old = group.roles["primary"]
        require(hello["me"] == group.addresses[old], "client did not discover the primary")
        report["maxWireVersion"] = hello["maxWireVersion"]
        report["advertisedVersion"] = client.server_info()["version"]
        report["suites"] = [upstream_driver.execute(driver, source, suite, uri)
                            for suite in upstream_driver.selection()]
        cases = [case for suite in report["suites"] for case in suite["passed"]]
        skipped = sum(len(s["skipped"]) for s in report["suites"])
        operations = sum(case["operations"] for case in cases)
        require((len(cases), skipped, operations) == (53, 2, 145), "unexpected upstream coverage")
        report["driverTotals"] = {"passed": len(cases), "skipped": skipped, "operations": operations}

        scripts = report["serverScripts"] = []
        for name, path in paths.items():
            if name != server_cases.INDEX:
                scripts.append(server_cases.execute(shell, name, path, uri))

        if rust:
            seeds = list(group.addresses)
            seeds.insert(0, seeds.pop(old))
            report["rustTransactionReplay"] = rust_repeat(rust, TRANSACTIONS, seeds, first=True)
            test = json.loads((rust[0] / "spec" / TRANSACTIONS).read_bytes())["tests"][0]
            outcome, = test["outcome"]
            expected = {(outcome["databaseName"], outcome["collectionName"]): outcome["documents"]}
            report["rustReadback"] = direct_readback(group, "rust-transaction", expected)

        # Run this case again in isolation because its sibling resets the same collection.
        # Expectations come directly from the original test, including the absent aborted row.
        report["transactionReplay"] = upstream_driver.execute(driver, source, TRANSACTIONS, uri, only=0)
        test = json.loads((source / "src/libmongoc/tests/json" / TRANSACTIONS).read_bytes())["tests"][0]
        outcome, = test["outcome"]
        expected = {(outcome["databaseName"], outcome["collectionName"]): outcome["documents"]}
        report["transactionDocumentIds"] = [row["_id"] for row in outcome["documents"]]
        reads = report["readback"] = [direct_readback(group, "before-election", expected)]
        require(reads[-1]["primary"] == old, "leadership changed before interruption")

        process = group.nodes[old]
        require(process.poll() is None, "primary already stopped")
        start = time.monotonic()
        process.kill()
        require(process.wait(timeout=15) == -signal.SIGKILL, "unexpected primary exit")
        del group.nodes[old]
        successor = new_primary(client, group, old)
        report["election"] = {"killed": old, "successor": successor,
                              "observedSeconds": round(time.monotonic() - start, 3)}
        reads.append(direct_readback(group, "survivors", expected))
        require(reads[-1]["primary"] == successor, "driver and direct checks disagree on successor")

        # The C test runner opens a separate single-host hello on its first
        # seed before the replica-set client is created. Start that probe
        # on the live secondary. Keep all seeds, including the failed one.
        secondary, = set(group.nodes) - {successor}
        order = [secondary, successor, old]
        seeds = ",".join(group.addresses[i] for i in order)
        retry_uri = f"mongodb://{seeds}/?replicaSet={replica.SET_NAME}"
        report["retrySeedOrder"] = order
        report["retryWithTwoVoters"] = upstream_driver.execute(driver, source, RETRY, retry_uri)
        if rust:
            report["rustRetryWithTwoVoters"] = rust_repeat(
                rust, "retryable-writes/unified/insertOne.json", [group.addresses[i] for i in order])
        marker = client.distributed_probe.get_collection(
            "writes", write_concern=WriteConcern(w="majority", wtimeout=10000))
        require(marker.insert_one(MARKER.copy()).acknowledged, "write after election was not acknowledged")
        expected[("distributed_probe", "writes")] = [MARKER]
        reads.append(direct_readback(group, "majority-write", expected))

        # A populated collection's default build quorum needs all three voters.
        # Keep the original test running while we restore the interrupted process.
        with ThreadPoolExecutor(max_workers=1) as worker:
            name = server_cases.INDEX
            task = worker.submit(server_cases.execute, shell, name, paths[name], uri)
            wait_for_index(client, task)
            group.launch(old, False)
            group.ready(old)
            scripts.append(task.result())
        report["indexBuildAcrossRejoin"] = {"observedActive": "a_1_b.x_1", "returnedMember": old}

    group.roles = group.elect(voters.hello("primary"))
    expected[("test", "index_arr1")] = [{"_id": 1, "a": 5, "b": [{"x": 1}]}, {"_id": 2, "a": 5, "b": []},
                                       {"_id": 3, "a": 5}, {"_id": 4, "a": 5, "b": []}]
    reads.append(direct_readback(group, "rejoined", expected, indexes=True))
    require(all(proc.poll() is None for proc in group.nodes.values()), "member unexpectedly exited")
    group.close()
    for i in range(group.size):
        group.launch(i, False)
    for i in range(group.size):
        group.ready(i)
    group.roles = group.elect(voters.hello("primary"))
    reads.append(direct_readback(group, "full-restart", expected, indexes=True))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--suite", choices=("all", "rust", "c-js"), default="all")
    parser.add_argument("--rust-jobs", type=int, default=4, choices=range(1, 9),
                        help="number of separate three-voter groups for the Rust sweep")
    parser.add_argument("--report", type=Path, required=True)
    args = parser.parse_args()
    if args.report.exists():
        parser.error("choose a new report path")
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    observers = pool_target.prepare(args.offline)
    rust = rust_runner.prepare(args.offline) if args.suite != "c-js" else None
    with tempfile.TemporaryDirectory(prefix="mako-mongo-upstream-") as tmp:
        directory = Path(tmp)
        if args.suite != "rust":
            driver, source = upstream_driver.build(args.offline)
            shell, paths = server_cases.prepare(directory, args.offline)
        binary = targets.freeze_executable(targets.binary_for("durable", args.offline), directory)
        # The upstream failure tests use configureFailPoint. Scope test mode to
        # these disposable loopback processes, including after a restart.
        start = directory / "launch"
        start.write_text(f'#!/bin/sh\nexec {shlex.quote(str(binary))} --setParameter enableTestCommands=1 "$@"\n')
        start.chmod(0o500)
        report = {"target": "mako-mongodb", "profile": "three local durable Mako Raft voters",
                  "sourceRevision": os.environ.get("MAKO_MONGODB_SOURCE_REVISION"),
                  "harnessSHA256": {p.name: sources.digest(p.read_bytes()) for p in HERE.glob("*.py")},
                  "binarySHA256": targets.binary_id(binary), "observer": observers,
                  "suite": args.suite,
                  "startedUTC": datetime.now(timezone.utc).isoformat()}
        before = time.monotonic()
        verdict = "passed"
        if args.suite != "rust":
            report.update(serverTests=sources.ORIGINS["release"], shell=shell_client.RELEASE,
                          driver=sources.C_DRIVER, driverBinarySHA256=targets.binary_id(driver))
            try:
                with voter_target.Group("durable", start, directory) as group:
                    exercise(group, (driver, source, shell, paths), report, rust)
            except Exception as error:
                # A failed replay must not prevent the independent Rust sweep.
                traceback.print_exc()
                report["exerciseError"] = str(error)[:1200]
                verdict = "failed"
        if rust:
            report["rust"] = rust_runner.execute(rust, start, bootstrap, args.rust_jobs)
            if report["rust"]["verdict"] != "passed":
                verdict = "failed"
        report.update(verdict=verdict, secondsIncludingStartup=round(time.monotonic() - before, 3))
    with args.report.open("x") as dest:
        json.dump(report, dest, sort_keys=True, indent=2)
        dest.write("\n")
    print(f"Distributed upstream checks {verdict} in {report['secondsIncludingStartup']} s. Report {args.report}")
    if verdict != "passed":
        raise SystemExit(1)


if __name__ == "__main__":
    main()
