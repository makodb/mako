"""Cross-check the pinned aggregation events without retaining any answers."""

from copy import deepcopy
import json

from examples import implies, require_success
from mongo80 import preferred_output as model
from mongo80.terms import check
from unified import eligible


def audit(suite, data, i):
    test = data["tests"][i]
    [action] = test["operations"]
    [group] = test["expectEvents"]
    entities = data["createEntities"]
    [client] = [e["client"] for e in entities if "client" in e]
    [db] = [e["database"] for e in entities if "database" in e]
    collections = [e["collection"] for e in entities if "collection" in e]
    database = suite == model.DATABASE
    if database:
        owner = db
        docs = []
        options = db["databaseOptions"]
        if "initialData" in data:
            raise ValueError("expected a session source")
    else:
        [owner, _] = collections
        options = owner["collectionOptions"]
        [initial] = data["initialData"]
        if initial["collectionName"] != owner["collectionName"] or initial["databaseName"] != db["databaseName"]:
            raise ValueError("incorrect source collection")
        docs = initial["documents"]
    if (action["object"] != owner["id"] or action["name"] != "aggregate" or group["client"] != client["id"]
            or db["client"] != client["id"] or any(c["database"] != db["id"] for c in collections)
            or collections[-1]["collectionName"] != ("coll0" if database else "coll1")
            or set(action) != {"object", "name", "arguments"} or set(options) != {"readPreference"}):
        raise ValueError("unrecognized aggregate example")
    check(model.DEFAULTS, client["uriOptions"], {}, suite + ".uri")
    check(model.PREFERENCE, options["readPreference"], {}, suite + ".owner")
    item = {"suite": suite, "testIndex": i, "documents": docs, "preference": options["readPreference"],
            "uri": client["uriOptions"], **action["arguments"]}
    plan = model.published(item)
    call, = (step for step in plan.steps if "client.preferred_output" in step.rules)
    require_success(call)
    [event] = call.expect.fields["events"]
    cmd = deepcopy(event["command"].fields)
    output = plan.steps[-1].request["collection"]
    if cmd["aggregate"] != (1 if database else call.request["collection"]):
        raise ValueError("incorrect aggregate namespace")
    cmd["aggregate"] = 1 if database else owner["collectionName"]
    last = cmd["pipeline"][-1]
    if last == {"$out": output}:
        last["$out"] = collections[-1]["collectionName"]
    elif last == {"$merge": {"into": output}}:
        last["$merge"]["into"] = collections[-1]["collectionName"]
    else:
        raise ValueError("unknown output stage")
    implies(group["events"], [{"commandStartedEvent": {"command": cmd}}], plan.name + ".started")
    return item, plan.name


def extract(root):
    folder = root / "src/libmongoc/tests/json/crud/unified"
    for suite in (model.COLLECTION, model.DATABASE):
        data = json.loads((folder / (suite + ".json")).read_text())
        for i, test in enumerate(data["tests"]):
            gate = eligible(data, test)
            key = {"suite": suite, "testIndex": i}
            if gate["gate"] == "other-version":
                yield None, {**key, "status": "other-version"}
                continue
            if gate["gate"] != "candidate" or "replicaset" not in gate["ordinary"]:
                raise ValueError("unreviewed aggregate output gate")
            item, name = audit(suite, data, i)
            yield item, {**key, "status": "checked", "history": name,
                         "assertions": ["startedFields", "concernAndPreference", "operationStatus"]}
