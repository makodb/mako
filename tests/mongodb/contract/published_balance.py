"""Pin the six load_balancers suites and each operation and event assertion."""

import json

from mongo80 import lb_programs as lb
from mongo80.terms import same_pattern

FILES = {lb.ROOT + key + ".json": key for key in lb.SCHEDULES}
GUARD = [{"topologies": ["load-balanced"]}]
BASE = ["loadBalanced", "privateRouters", "operationOutcomes"]
CHANNELS = {"command": "orderedCommands", "cmap": "orderedPoolEvents"}


def exact(left, right):
    if json.dumps(left, sort_keys=True) != json.dumps(right, sort_keys=True):
        raise ValueError("unreviewed load balancer fixture")


def guard(key, i):
    if (key, i) == lb.SECURE:
        return [{"auth": True}]
    if key == lb.SDAM and i == 1:
        return [{"minServerVersion": "4.4.7"}]
    if (key == lb.CURSOR and i in (7, 9) or key == lb.SDAM and not i or key == lb.TXN and i in (6, 7, 8)):
        return [{"serverless": "forbid"}]
    return None


def checks(key, index):
    actions, groups = lb.template(key, index)
    names = BASE.copy()
    if (key, index) == lb.SECURE:
        names.append("auth")
    if any(op["name"] == "failPoint" for op in actions):
        names.append("serverFailCommand")
    names.extend(CHANNELS[g.get("eventType", "command")] for g in groups)
    return names


def audit(key, data):
    entities, initial = lb.layout(key)
    header = {"schemaVersion": "1.4" if key == lb.SDAM else "1.3",
              "runOnRequirements": GUARD, "createEntities": entities, "initialData": initial}
    exact({k: v for k, v in data.items() if k not in ("description", "tests", "_yamlAnchors")}, header)
    exact(len(data["tests"]), len(lb.SCHEDULES[key]))
    for index, test in enumerate(data["tests"]):
        actions, groups = lb.template(key, index)
        expected = {"operations": actions}
        if requirements := guard(key, index):
            expected["runOnRequirements"] = requirements
        if groups:
            expected["expectEvents"] = groups
        exact({k: v for k, v in test.items() if k != "description"}, expected)
        # Keep BSON field order in application inputs, including index keys.
        if not same_pattern([a.get("arguments") for a in actions],
                            [a.get("arguments") for a in test["operations"]]):
            raise ValueError("load balanced operation argument order changed")


def extract(root):
    for file, key in FILES.items():
        data = json.loads((root / "src/libmongoc/tests/json" / file).read_bytes())
        audit(key, data)
        for i in range(len(data["tests"])):
            plan = lb.program(key, i)
            yield {"suite": plan.suite, "testIndex": i, "history": plan.name, "status": "checked",
                   "assertions": checks(key, i)}


def linked(row):
    key = FILES[row["suite"]]
    index = row["testIndex"]
    plan = lb.program(key, index)
    if (row.get("gate") != "conditional" or row.get("history") != plan.name
            or row.get("checked") != checks(key, index)
            or row.get("ordinary") != [] or row.get("topologies") != ["load-balanced"]):
        raise ValueError("unreviewed load balanced case")
    exact(row.get("fileRequirements"), GUARD)
    exact(row.get("testRequirements"), guard(key, index))
    exact(row.get("operations"), [o["name"] for o in plan.steps[0].request["operations"]])
    return plan


def assertions(index, actions, groups=(), logs=()):
    root = f"/tests/{index}"
    expected = {}
    for i, op in enumerate(actions):
        path = f"{root}/operations/{i}"
        kind = "success"
        for field, value in (("expectError", "error"), ("expectResult", "result"), ("ignoreResultAndError", "ignored")):
            if field in op:
                path, kind = path + "/" + field, value
        expected[path] = (kind, op["name"], None)
    for i, g in enumerate(groups):
        path = f"{root}/expectEvents/{i}"
        kind = g.get("eventType", "command")
        expected[path] = ("eventGroups", g["client"], kind, len(g["events"]), g.get("ignoreExtraEvents", False))
        for j, ev in enumerate(g["events"]):
            expected[f"{path}/events/{j}"] = ("events", next(iter(ev)), kind)
    for i, g in enumerate(logs):
        path = f"{root}/expectLogMessages/{i}"
        expected[path] = ("expectLogMessages", g["client"], None, len(g["messages"]), g.get("ignoreExtraMessages", False))
        for j, msg in enumerate(g["messages"]):
            expected[f"{path}/messages/{j}"] = ("messages", msg["component"], None)
    return expected


def verify_site(expected, site):
    given = (site["kind"], site["subject"], site.get("channel"))
    if site["kind"] in ("eventGroups", "expectLogMessages"):
        given += (site.get("count"), site.get("ignoreExtra"))
    if not same_pattern(expected.get(site["path"]), given):
        raise ValueError("unreviewed load balancer assertion")


def disposition(row, site):
    plan = linked(row)
    verify_site(assertions(plan.index, *lb.template(FILES[row["suite"]], plan.index)), site)
    return "modeled", "serverInstallation" if site["subject"] == "failPoint" else "balancedPools/" + site["kind"]
