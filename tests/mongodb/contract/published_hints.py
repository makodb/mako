"""Audit the acknowledged status, hint, filter and client event from pinned tests."""

import json

from examples import implies
from mongo80 import silent_hints as model
from mongo80.terms import check
from unified import eligible


def audit(suite, data, i):
    test = data["tests"][i]
    [initial] = data["initialData"]
    [action] = test["operations"]
    [group] = test["expectEvents"]
    entities = data["createEntities"]
    [client] = [e["client"] for e in entities if "client" in e]
    [db] = [e["database"] for e in entities if "database" in e]
    [collection] = [e["collection"] for e in entities if e.get("collection", {}).get("id") == action["object"]]
    if (action["name"] != suite.removesuffix(model.SUFFIX).split("-")[0]
            or action["object"] != collection["id"] or group["client"] != client["id"]
            or collection["database"] != db["id"] or db["client"] != client["id"]
            or db["databaseName"] != initial["databaseName"] or "outcome" in test
            or collection["collectionName"] != initial["collectionName"] or "expectError" in action):
        raise ValueError("unrecognized hinted write setup")
    check({"writeConcern": model.CONCERN}, collection["collectionOptions"], {}, suite)
    item = {"suite": suite, "testIndex": i, "documents": initial["documents"], "arguments": action["arguments"]}
    plan = model.published(item)
    _, *steps, _ = plan.steps
    [step] = [s for s in steps if s.command]
    [started] = step.expect.fields["events"]
    case, = (c for c in model.CASES if "driver-" + c.name == plan.name)
    peer, (silent,) = case.compile()
    check(case.arguments(), action["arguments"], {}, plan.name + ".options")
    if silent is not None or len(peer.steps) != len(steps):
        raise ValueError("inconsistent silent script")
    target = steps[0].request["collection"]
    cmd = started["command"].fields
    if cmd[step.command] != target or steps[0].expect.fields["acknowledged"] is not False:
        raise ValueError("incorrect concern or target")
    mapped = {**cmd, step.command: initial["collectionName"]}
    implies(group["events"], [{"commandStartedEvent": {"command": mapped}}], plan.name + ".started")
    result = None if step.command == "findAndModify" else {"acknowledged": {"$$unsetOrMatches": False}}
    if action["expectResult"] != {"$$unsetOrMatches": result} or step.expect.fields["reply"] != {}:
        raise ValueError("unexpected unacknowledged write result")
    return item, plan.name


def extract(root):
    folder = root / "src/libmongoc/tests/json/crud/unified"
    for method in model.METHODS:
        suite = method + model.SUFFIX
        data = json.loads((folder / (suite + ".json")).read_text())
        for i, test in enumerate(data["tests"]):
            gate = eligible(data, test)
            key = {"suite": suite, "testIndex": i}
            if gate["gate"] == "other-version":
                yield None, {**key, "status": "other-version"}
                continue
            if gate["gate"] != "candidate" or "single" not in gate["ordinary"]:
                raise ValueError("unreviewed unacknowledged write gate")
            item, name = audit(suite, data, i)
            yield item, {**key, "status": "checked", "history": name,
                         "assertions": ["startedFields", "unacknowledged"]}
