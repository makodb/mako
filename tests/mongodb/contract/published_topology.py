"""Trace C driver SDAM examples to public pool observations."""

import json

from mongo80 import topology_events as model
from unified import eligible


def lifecycle_event(raw, row):
    if model.FIRST in row:
        if raw != {"topologyOpeningEvent": {}}:
            raise ValueError("unexpected topology opening")
    elif model.LAST in row:
        if raw != {"topologyClosedEvent": {}}:
            raise ValueError("unexpected topology closure")
    else:
        if set(raw) != {"topologyDescriptionChangedEvent"}:
            raise ValueError("missing topology change")
        expected = raw["topologyDescriptionChangedEvent"]
        if not expected:
            return
        if expected != {"previousDescription": {"type": row[model.CHANGE + "previous_description"]},
                        "newDescription": {"type": row[model.CHANGE + "new_description"]}}:
            raise ValueError("wrong topology transition")


def lifecycle(data, name, plan):
    test, = data["tests"]
    gate = eligible(data, test)
    if (gate["ordinary"] != [{"standalone": "single"}.get(name, name)] or gate["gate"] != "candidate"
            or set(data) != {"description", "schemaVersion", "runOnRequirements", "tests"}
            or set(test) != {"description", "operations", "expectEvents"}):
        raise ValueError("unreviewed topology lifecycle")
    client = {"id": "client", "observeEvents": [
        "topologyDescriptionChangedEvent", "topologyOpeningEvent", "topologyClosedEvent"]}
    if name == "sharded":
        client["useMultipleMongoses"] = True
    init, wait, close = test["operations"]
    callbacks, pop, push, destroy = plan.steps[2:]
    if (init != {"name": "createEntities", "object": "testRunner", "arguments": {"entities": [{"client": client}]}}
            or callbacks.request.get("observeLifecycle") is not True or plan.direct is not False):
        raise ValueError("missing lifecycle observer")
    count = pop.expect.fields["topologies"].minimum
    if (pop.request["count"] != count or wait != {"name": "waitForEvent", "object": "testRunner",
            "arguments": {"client": "client", "event": {"topologyDescriptionChangedEvent": {}}, "count": count}}):
        raise ValueError("wrong topology change count")
    if (close != {"name": "close", "object": "client"} or push.request["api"] != model.POOL + "push"
            or destroy.request["api"] != model.POOL + "destroy"):
        raise ValueError("missing topology closure")
    group, = test["expectEvents"]
    if group != {"client": "client", "eventType": "sdam", "ignoreExtraEvents": False, "events": group["events"]}:
        raise ValueError("unexpected topology event options")
    for event, row in zip(group["events"], destroy.expect.fields["discovery"], strict=True):
        lifecycle_event(event, row)
    return ["createEntities", "waitForEvent", "close", "topologyEvents"]


def lifecycles(root):
    for name in model.PROFILES:
        suite = model.ROOT + name + model.LIFECYCLE
        data = json.loads((root / "src/libmongoc/tests/json" / (suite + ".json")).read_text())
        plan = model.history(name)
        yield {"suite": suite, "testIndex": 0, "status": "checked", "history": plan.name,
               "assertions": lifecycle(data, name, plan)}
