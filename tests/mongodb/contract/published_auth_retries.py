"""Audit every source pointer in the authenticated retry suites."""

import json

from mongo80 import auth_retries as retry

SUITES = {name + ".json" for name in retry.OPERATIONS}
CHECKS = ["authReplica", "failCommandTwice", "pingError", "operationSuccess", "checkoutSequence", "commandSequence"]
GUARD = [{"minServerVersion": "4.2", "topologies": ["replicaset", "sharded", "load-balanced"], "auth": True}]


def exact(given, wanted):
    if json.dumps(given, sort_keys=True) != json.dumps(wanted, sort_keys=True):
        raise ValueError("changed authenticated handshake fixture")


def requirements(suite, index):
    if suite == retry.WRITE and index < 2:
        return [{"minServerVersion": "8.0", "serverless": "forbid"}]
    if suite == retry.READ and index // 2 in (2, 3, 6, 15):
        return [{"serverless": "forbid"}]
    return None


def audit(plan, data):
    step, = plan.steps
    req = step.request
    db = req["database"]
    entities = [{"client": {"id": "client", "useMultipleMongoses": False, "observeEvents": req["observe"],
                            "uriOptions": {"appName": req["appName"]}}},
                {"database": {"id": "database", "client": "client", "databaseName": db}},
                {"collection": {"id": "collection", "database": "database", "collectionName": req["collection"]}}]
    initial = [{"collectionName": req["collection"], "databaseName": db, "documents": req["initial"]}]
    title = "retryable " + ("reads" if plan.suite == retry.READ else "writes") + " handshake failures"
    exact({k: v for k, v in data.items() if k != "tests"},
          {"description": title, "schemaVersion": "1.4", "runOnRequirements": GUARD,
           "createEntities": entities, "initialData": initial})
    exact(len(data["tests"]), len(retry.OPERATIONS[plan.suite]) * 2)
    op = req["operation"]
    # The second label mentions a server error but has the identical
    # connection-close instruction. Never count either as a code 91 test.
    label = "server error (ShutdownInProgress)" if plan.index % 2 else "network error"
    name = op["object"] + "." + op["name"] + " succeeds after retryable handshake " + label
    control = {"name": "failPoint", "object": "testRunner",
               "arguments": {"client": "client", "failPoint": req["control"]}}
    ping = {"name": "runCommand", "object": "database", "arguments": {"commandName": "ping", "command": req["ping"]},
            "expectError": {"isError": True}}
    expected = {"description": name, "operations": [control, ping, op],
                "expectEvents": [{"client": "client", "eventType": "cmap", "events": step.expect["checkout"]},
                                 {"client": "client", "events": step.expect["events"]}]}
    conditions = requirements(plan.suite, plan.index)
    if conditions:
        expected["runOnRequirements"] = conditions
    exact(data["tests"][plan.index], expected)
    exact(step.rules, (retry.NETWORK,))
    return CHECKS.copy()


def extract(root):
    for suite, cases in retry.OPERATIONS.items():
        data = json.loads((root / "src/libmongoc/tests/json" / (suite + ".json")).read_bytes())
        for i in range(2 * len(cases)):
            plan = retry.program(suite, i)
            yield {"suite": suite, "testIndex": i, "history": plan.name, "status": "checked",
                   "assertions": audit(plan, data)}


def linked(row):
    index = row["testIndex"]
    suite = row["suite"].removesuffix(".json")
    plan = retry.program(suite, index)
    if (row.get("gate") != "conditional" or row.get("history") != plan.name or row.get("checked") != CHECKS
            or row.get("ordinary") != [] or row.get("topologies") != sorted(GUARD[0]["topologies"])):
        raise ValueError("unreviewed authenticated case")
    exact(row.get("fileRequirements"), GUARD)
    exact(row.get("testRequirements"), requirements(suite, index))
    return plan


def disposition(row, site):
    plan = linked(row)
    step, = plan.steps
    prefix = f"/tests/{plan.index}"
    expected = {
        "/operations/0": ("success", "failPoint", None, "failCommandTwice"),
        "/operations/1/expectError": ("error", "runCommand", None, "pingError"),
        "/operations/2": ("success", step.request["operation"]["name"], None, "operationSuccess"),
    }
    for i, (channel, sequence, label) in enumerate((("cmap", "checkout", "checkoutSequence"),
                                                    ("command", "events", "commandSequence"))):
        path = f"/expectEvents/{i}"
        expected[path] = ("eventGroups", "client", channel, label)
        for j, event in enumerate(step.expect[sequence]):
            expected[path + f"/events/{j}"] = ("events", next(iter(event)), channel, label)
    key = site["path"].removeprefix(prefix)
    if key not in expected or not site["path"].startswith(prefix):
        raise ValueError("unknown authenticated source path")
    kind, name, channel, basis = expected[key]
    if ((site["kind"], site["subject"], site.get("channel")) != (kind, name, channel)
            or kind == "eventGroups" and (site.get("count") != 4 or site.get("ignoreExtra") is not False)):
        raise ValueError("wrong authenticated event shape")
    return "modeled", "serverInstallation" if basis == "failCommandTwice" else "authenticated/" + basis
