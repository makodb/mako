"""Audit unauthenticated unified runner greetings and per-client event groups."""

import json

from examples import asserted, require_success
from mongo80 import runner_sensitive as model
from published_runner import series
from unified import eligible


def audit(data, index, plan):
    test = data["tests"][index]
    gate = eligible(data, test)
    entities, databases, ops, groups = [], [], [], []
    for i, setting in enumerate(plan.settings):
        actor, db = f"client{i}", f"database{i}"
        client = {"id": actor, "observeEvents": ["commandStartedEvent", "commandSucceededEvent"]}
        if setting is not None:
            client["observeSensitiveCommands"] = setting
        entities.append({"client": client})
        databases.append({"database": {"id": db, "client": actor, "databaseName": model.SUITE}})
        observed = []
        for step in plan.steps[i * plan.width:(i + 1) * plan.width]:
            if not step.command:
                continue
            require_success(step)
            name = next(iter(step.request["command"]))
            if step.request["database"] != model.SUITE or step.request["api"] != model.api_peer.API:
                raise ValueError("unverified database greeting")
            ops.append({"name": "runCommand", "object": db,
                        "arguments": {"commandName": name, "command": step.request["command"]}})
            observed.extend(step.expect.fields["observed"][actor])
        groups.append((actor, observed))
    requirements = {"runOnRequirements": [{"minServerVersion": "4.9"}]} if index in (3, 4) else {}
    fields = {"description", "schemaVersion", "runOnRequirements", "createEntities", "tests"}
    if (set(data) != fields or data["runOnRequirements"] != [{"auth": False}]
            or json.dumps(data["createEntities"], sort_keys=True) != json.dumps(entities + databases, sort_keys=True)
            or gate["gate"] != "candidate" or "single" not in gate["ordinary"]
            or set(test) != {"description", "operations", "expectEvents", *requirements}
            or any(test[k] != v for k, v in requirements.items())
            or json.dumps(test["operations"]) != json.dumps(ops)):
        raise ValueError("unreviewed runner greeting fixture")
    for group, (actor, observed) in zip(test["expectEvents"], groups, strict=True):
        if set(group) != {"client", "events"} or group["client"] != actor:
            raise ValueError("unexpected monitored client")
        for source, event in zip(group["events"], observed, strict=True):
            phase, = event
            field = "command" if phase == "commandStartedEvent" else "reply"
            if (set(source) != {phase} or set(source[phase]) != {"commandName", field}
                    or source[phase]["commandName"] != event[phase]["commandName"]):
                raise ValueError("unreviewed greeting callback")
            asserted(source[phase][field], event[phase][field], field)
    return ["operationStatus", "commandEvents"]


def extract(root):
    data = series(model.SUITE, root)
    for index in model.CASES:
        plan = model.program(index)
        yield {"suite": "unified/" + model.SUITE, "testIndex": index, "history": plan.name,
               "status": "checked", "assertions": audit(data, index, plan)}
