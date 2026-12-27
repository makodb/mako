"""Bind the seven auth-gated discovery tests, including the two file variants."""

import json

from mongo80 import auth_monitor as model
from published_auth_retries import exact

CHECKS = ["authenticatedSingle", "saslContinue", "eventWaits", "eventSequence", "collectionEffect"]
SUITES = {model.ROOT + key + ".json" for key in model.ALL}
TITLES = {
    "auth-error": "Reset server and pool after AuthenticationFailure error",
    "auth-misc-command-error": "Reset server and pool after misc command error",
    "auth-network-error": "Reset server and pool after network error during authentication",
    "auth-network-timeout-error": "Reset server and pool after network timeout error during authentication",
    "auth-shutdown-error": "Reset server and pool after shutdown error during authentication",
    model.CHECKOUT: "Pool is cleared before connection is closed (authentication error)",
    model.BACKGROUND: "Pool is cleared on authentication error during minPoolSize population",
}


def selected(row):
    return row.get("suite") in SUITES and row.get("testIndex") == 0


def guard(key):
    topologies = ["single"] if key == model.BACKGROUND else ["single", "replicaset", "sharded"]
    req = {"minServerVersion": "4.4", "serverless": "forbid", "topologies": topologies}
    if key in model.ERRORS:
        req["auth"] = True
    return [req]


def operation(name, args, *, insert=False):
    return {"name": name, "object": "collection" if insert else "testRunner", "arguments": args}


def expectation(plan):
    key = plan.suite.removeprefix(model.ROOT)
    step, = plan.steps
    req = step.request
    client = {"id": "client", "observeEvents": req["observe"], "uriOptions": req["options"]}
    entities = [{"client": client}]
    if key != model.BACKGROUND:
        client["useMultipleMongoses"] = False
        entities.extend([{"database": {"id": "database", "client": "client", "databaseName": req["database"]}},
                         {"collection": {"id": "collection", "database": "database",
                                         "collectionName": req["collection"]}}])
    ops = [operation("failPoint", {"client": "setupClient", "failPoint": req["control"]}),
           operation("createEntities", {"entities": entities})]
    if key != model.BACKGROUND:
        ops.append({**operation("insertMany", {"documents": req["rejected"]}, insert=True),
                    "expectError": {"isError": True}})
    events = [{"client": "client", "event": wait, "count": 1} for wait in req["waits"]]
    ops.extend(operation("waitForEvent", spec) for spec in events)
    test = {"description": TITLES[key], "operations": ops}
    if key in model.ERRORS:
        ops.append(operation("insertMany", {"documents": req["recovered"]}, insert=True))
        ops.extend(operation("assertEventCount", spec) for spec in events)
        test["outcome"] = [{"databaseName": req["database"], "collectionName": req["collection"],
                            "documents": step.expect["after"].members}]
    else:
        test["runOnRequirements"] = [{"auth": True}]
    if key != model.BACKGROUND:
        test["expectEvents"] = [{"client": "client", "eventType": "cmap" if key == model.CHECKOUT else "command",
                                 "events": step.expect["events"]}]
    return test


def audit(plan, data):
    key = plan.suite.removeprefix(model.ROOT)
    req = plan.steps[0].request
    title = {model.BACKGROUND: "pool-cleared-on-min-pool-size-population-error",
             model.CHECKOUT: "pool-clear-on-error-checkout"}.get(key, key)
    file = {"description": title, "schemaVersion": "1.4", "runOnRequirements": guard(key),
            "createEntities": [{"client": {"id": "setupClient", "useMultipleMongoses": False}}]}
    if "initial" in req:
        file["initialData"] = [{"databaseName": req["database"], "collectionName": req["collection"],
                                "documents": req["initial"]}]
    exact({k: v for k, v in data.items() if k != "tests"}, file)
    exact(data["tests"][plan.index], expectation(plan))
    return CHECKS[:3] if key == model.BACKGROUND else CHECKS[:4] if key == model.CHECKOUT else CHECKS.copy()


def extract(root):
    for plan in model.histories():
        data = json.loads((root / "src/libmongoc/tests/json" / (plan.suite + ".json")).read_bytes())
        yield {"suite": plan.suite, "testIndex": plan.index, "history": plan.name, "status": "checked",
               "assertions": audit(plan, data)}


def linked(row):
    if not selected(row):
        raise ValueError("expected authentication discovery source")
    key = row["suite"].removeprefix(model.ROOT).removesuffix(".json")
    plan = model.program(key)
    checks = CHECKS[:3] if key == model.BACKGROUND else CHECKS[:4] if key == model.CHECKOUT else CHECKS
    if (row.get("gate") != "conditional" or row.get("history") != plan.name or row.get("checked") != checks
            or row.get("ordinary") != [] or row.get("topologies") != sorted(guard(key)[0]["topologies"])):
        raise ValueError("unreviewed authenticated discovery")
    exact(row.get("fileRequirements"), guard(key))
    exact(row.get("testRequirements"), None if key in model.ERRORS else [{"auth": True}])
    return plan


def disposition(row, site):
    plan = linked(row)
    test = expectation(plan)
    expected = {}
    for i, op in enumerate(test["operations"]):
        path = f"/tests/0/operations/{i}"
        error = "expectError" in op
        expected[path + ("/expectError" if error else "")] = ("error" if error else "success", op["name"], None)
    if "outcome" in test:
        expected["/tests/0/outcome/0"] = ("outcome", plan.steps[0].request["collection"], None)
        if site["kind"] == "outcome" and site.get("database") != plan.steps[0].request["database"]:
            raise ValueError("wrong authentication outcome")
    if "expectEvents" in test:
        group, = test["expectEvents"]
        path = "/tests/0/expectEvents/0"
        expected[path] = ("eventGroups", "client", group["eventType"])
        for i, item in enumerate(group["events"]):
            expected[f"{path}/events/{i}"] = ("events", next(iter(item)), group["eventType"])
        if site["kind"] == "eventGroups" and (
                site.get("count") != len(group["events"]) or site.get("ignoreExtra") is not False):
            raise ValueError("wrong authentication event sequence")
    if expected.get(site["path"]) != (site["kind"], site["subject"], site.get("channel")):
        raise ValueError("unaccounted authenticated monitoring assertion")
    return "modeled", ("serverInstallation" if site["subject"] == "failPoint"
                       else "authMonitoring/" + site["kind"])
