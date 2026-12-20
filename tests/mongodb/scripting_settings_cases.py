"""Compare scripting policy while restarting an authenticated server."""
import json
import os
from pathlib import Path
import tempfile

from authorization_cases import ADMIN, DB, command, endpoint, expect_denied, grant, login
from integration import client
from javascript_cases import call, project
from js_accumulator_cases import group, spec as accumulator
from map_reduce_cases import mr
import server_features


def check(rows, db, disabled):
    where = {"find": "c", "filter": {"$where": "this.n===3"}}
    function = project(call("function(n){return n+1}"))
    for name, spec in [
        ("where", where), ("function", function),
        ("empty-where", {**where, "find": "absent"}),
        ("empty-function", {**function, "aggregate": "absent"}),
        ("invalid-where", {"find": "absent", "filter": {"$where": 3}}),
        ("invalid-function", project({"$function": {}})),
        ("accumulator", group(accumulator())),
        ("empty-accumulator", group(accumulator(), source="absent")),
        ("mapReduce", mr()),
        ("empty-mapReduce", mr(source="absent")),
    ]:
        result = command(db, spec)
        rows[("off-" if disabled else "on-") + name] = result
    for source in ["c", "absent"]:
        for level in ["queryPlanner", "executionStats", "allPlansExecution"]:
            reply = command(db, {"explain": mr(source), "verbosity": level})
            key = ("off-" if disabled else "on-") + f"explain-{source}-{level}"
            if "code" in reply:
                rows[key] = reply
            else:
                rows[key] = [s.get("nReturned") for s in reply["stages"]]
    if disabled:
        assert rows["off-where"]["code"] == 6108304
        assert rows["off-function"]["code"] == 31264
        assert rows["off-accumulator"]["code"] == 31264
        assert rows["off-mapReduce"]["code"] == 31264
        assert rows["off-empty-mapReduce"]["results"] == []
    else:
        assert rows["on-where"]["cursor"]["firstBatch"][0]["n"] == 3
        assert rows["on-function"]["cursor"]["firstBatch"][0]["v"] == 4.0
        assert rows["on-accumulator"]["cursor"]["firstBatch"][0]["result"] == 3.0
        assert rows["on-mapReduce"]["results"] == [{"_id": 1.0, "value": 3.0}]


def observe(binary, reference, log):
    rows = {}
    with tempfile.TemporaryDirectory(prefix="scripting-") as directory:
        data = Path(directory)
        with endpoint(binary, data, log, reference, ["--noscripting"]) as (addr, digest):
            with client(addr) as anon:
                anon.admin.command(ADMIN)
                expect_denied(anon[DB], project(call()))
            with login(addr) as root:
                security = root.admin.command("getCmdLineOpts")["parsed"]["security"]
                assert security["javascriptEnabled"] is False and security["authorization"] == "enabled"
                root[DB].c.insert_one({"_id": 1, "n": 3})
                grant(root, "reader", ["read"])
            with login(addr, "reader", DB) as reader:
                server_features.machine(reader, scripting=False)
                check(rows, reader[DB], True)
        with endpoint(binary, data, log, reference) as (addr, second):
            assert second == digest
            with login(addr, "reader", DB) as reader:
                server_features.machine(reader)
                check(rows, reader[DB], False)
    return rows, digest


def main():
    if not Path("/.dockerenv").exists() and not Path("/run/.containerenv").exists():
        raise RuntimeError("scripting settings tests require a container")
    target = Path(os.environ["CARGO_TARGET_DIR"])
    paths = json.loads((target / "mongo-tools/paths.json").read_text())
    results = target / "mongodb-scripting"
    results.mkdir(exist_ok=True)
    with (results / "mongo.log").open("w") as log:
        expected, _ = observe(paths["mongod"], True, log)
    with (results / "mako.log").open("w") as log:
        actual, digest = observe(target / "debug/mako-mongodb", False, log)
    diff = [(k, actual[k], expected[k]) for k in expected if actual[k] != expected[k]]
    assert not diff, diff
    print(json.dumps({"binary_sha256": digest, "scripting_checks": len(expected), "durable_restart": True}))


if __name__ == "__main__":
    main()
