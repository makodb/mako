"""Compare the SDAM integration edition to its unified replacement before taking any coverage."""

from copy import deepcopy
import json

from mongo80 import monitor_recovery as monitor, pool_recovery, server_recovery
from mongo80.terms import require
from published_recovery import CLEAR, UNKNOWN, count_event

ROOT = "server_discovery_and_monitoring/"
EVENTS = {"ServerMarkedUnknownEvent": UNKNOWN, "PoolClearedEvent": CLEAR}


def equal(actual, expected, context):
    require(json.dumps(actual, sort_keys=True) == json.dumps(expected, sort_keys=True), "SDAM integration " + context)


def translated(op, threads):
    item = deepcopy(op)
    name = item["name"]
    args = item.get("arguments", {})
    if item.pop("error", False):
        item["expectError"] = {"isError": True}
    if "result" in item:
        item["expectResult"] = item.pop("result")
    if name in ("waitForEvent", "assertEventCount"):
        return count_event(EVENTS[args["event"]], args["count"], wait=name == "waitForEvent")
    if name == "configureFailPoint":
        item["name"] = "failPoint"
        args["client"] = "setupClient"
    elif name == "startThread":
        key = args["name"]
        require(key not in threads, "duplicate thread")
        threads[key] = "thread" + str(len(threads))
        return None
    elif name in ("runOnThread", "waitForThread"):
        args["thread"] = threads[args.pop("name")]
        if "operation" in args:
            args["operation"] = translated(args["operation"], threads)
    elif name == "runAdminCommand":
        item.update(name="runCommand", object="adminDatabase")
        args["commandName"] = item.pop("command_name")
        if "readPreference" in args:
            equal(args["readPreference"], {"mode": "Secondary"}, "freeze preference")
            args["readPreference"]["mode"] = "secondary"
    elif name == "waitForPrimaryChange":
        args.update(client="client", priorTopologyDescription="topologyDescription")
    else:
        require(name in ("insertMany", "insertOne", "find", "wait"), "unsupported legacy action")
    return item


def normalized(test):
    threads = {}
    expected = []
    if "failPoint" in test:
        expected.append({"name": "failPoint", "object": "testRunner",
                         "arguments": {"client": "setupClient", "failPoint": test["failPoint"]}})
    for op in test["operations"]:
        if op["name"] == "recordPrimary":
            expected.extend([
                {"name": "recordTopologyDescription", "object": "testRunner",
                 "arguments": {"client": "client", "id": "topologyDescription"}},
                {"name": "assertTopologyType", "object": "testRunner",
                 "arguments": {"topologyDescription": "topologyDescription", "topologyType": "ReplicaSetWithPrimary"}},
            ])
        elif action := translated(op, threads):
            expected.append(action)
    return expected, [{"thread": {"id": t}} for t in threads.values()]


def verify(old, new, suite, index):
    """Compare operation order, fault position, waits, effects and projected event payloads."""
    test, current = old["tests"][index], new["tests"][index]
    equal(test["description"], current["description"], "title")
    database, collection = old["database_name"], old["collection_name"]

    def contents(docs):
        return [{"databaseName": database, "collectionName": collection, "documents": docs}]

    equal(contents(old["data"]), new["initialData"], "initial documents")
    equal(contents(test["outcome"]["collection"]["data"]), current["outcome"], "final documents")
    entities = [e for op in current["operations"] if op["name"] == "createEntities"
                for e in op["arguments"]["entities"]]
    client, = [e["client"] for e in entities if "client" in e]
    equal(test["clientOptions"], client["uriOptions"], "URI options")
    operations, threads = normalized(test)
    equal(threads, [e for e in entities if "thread" in e], "threads")
    events = []
    for item in test.get("expectations", []):
        e = item["command_started_event"]
        equal(sorted(e), ["command", "command_name", "database_name"], "event fields")
        events.append({"commandStartedEvent": {"commandName": e["command_name"],
                                               "command": e["command"], "databaseName": e["database_name"]}})
    equal([{"client": "client", "eventType": "command", "events": events}] if events else [],
          current.get("expectEvents", []), "command events")
    current_ops = deepcopy([op for op in current["operations"] if op["name"] != "createEntities"])
    standalone = {}
    if (suite, index) in monitor.SHORT:
        program = monitor.integration(suite, index)
        short, = [op["arguments"]["failPoint"] for op in operations if op["name"] == "failPoint"]
        long, = [op["arguments"]["failPoint"] for op in current_ops if op["name"] == "failPoint"]
        equal(short, server_recovery.setting(program), "two greeting failures")
        equal(long["mode"], {"times": 4}, "unified count")
        long["mode"] = {"times": 2}
        standalone["history"] = program.name
        if suite == monitor.TIMEOUT:
            observer = pool_recovery.integration_timeout()
            step, = observer.steps
            equal(step.request["install"], short, "pool observer input")
            assertion = program.steps[-3].review
            equal(assertion.rule, monitor.EXACT, "independent C count predicate")
            equal(assertion.expect.fields["heartbeatErrors"].fields["unknownCount"], 1, "C unknown count")
            current_ops.extend([count_event(UNKNOWN, step.expect["finalUnknown"]),
                                count_event(CLEAR, step.expect["finalCount"])])
            standalone["poolHistory"] = observer.name
    equal(operations, current_ops, "operations " + suite + str(index))
    return {"operations": len(operations), "commandEvents": len(events), **standalone}


def rows(root, indexed):
    folder = root / "src/libmongoc/tests/json" / ROOT
    programs = {(r["suite"], r["testIndex"]): r for r in indexed}
    output = []
    for file in sorted((folder / "integration").glob("*.json")):
        old = json.loads(file.read_bytes())
        new = json.loads((folder / "unified" / file.name).read_bytes())
        equal(len(old["tests"]), len(new["tests"]), "case count")
        gates = []
        for clause in old["runOn"]:
            minimum = clause["minServerVersion"]
            if minimum == "4.9":
                require(file.stem in (monitor.NETWORK, monitor.COMMAND), "changed minimum version")
                minimum = "4.4.7"
            gates.append({"minServerVersion": minimum, "serverless": "forbid",
                          "topologies": clause.get("topology", ["single", "replicaset", "sharded"])})
        equal(gates, new["runOnRequirements"], "deployment conditions")
        for index in range(len(old["tests"])):
            linked = programs[monitor.ROOT + file.name, index]
            output.append({"source": ROOT + "integration/" + file.name, "testIndex": index,
                           "runOn": old["runOn"], "unified": linked["suite"], "unifiedHistory": linked["history"],
                           **verify(old, new, file.stem, index)})
    require(len(output) == 14 and sum("history" in r for r in output) == 3, "legacy SDAM case count")
    return output
