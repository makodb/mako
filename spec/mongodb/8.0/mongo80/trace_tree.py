"""One instrumented client with positive and negative unified span assertions."""

from . import fail_points, trace_fields, trace_prose as prose
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains


MODES = {"default": {}, "disabled": {"enableCommandPayload": False}, "enabled": {"enableCommandPayload": True}}
CLIENT = "traceReader"


def assertions():
    command = {"name": "find", "attributes": {"db.command.name": "find", "db.namespace": prose.DB}}
    operation = {"name": trace_fields.LABEL, "attributes": {"db.operation.name": "find"}}
    tree = [{**operation, "nested": [command]}]
    wrong = [{**operation, "nested": [dict(command, attributes={"db.command.name": "getMore"})]}]
    for option in ({}, {"ignoreExtraSpans": False}, {"ignoreExtraSpans": True}):
        for nodes in (tree, [], [operation], wrong, [dict(operation, nested=[command, command])]):
            yield {"client": CLIENT, "spans": nodes, **option}


def histories():
    for i, (name, policy) in enumerate(MODES.items()):
        req = {"observer": "java", "case": 21, "registry": True, "environment": {},
               "action": "tree", "database": prose.DB, "collection": prose.COLLECTION,
               "client": CLIENT, "observeTracingMessages": policy, "checks": list(assertions())}
        expected = {"result": "ok", "count": 0, "commands": ["find"],
                    "captured": name == "enabled", "details": name == "enabled", "payloadOutsideCommand": False,
                    "matches": [True, False, False, False, False] * 2 + [True, True, True, False, False]}
        step = Check("find", req, ("client.span_tree_" + name,), Contains(expected))
        yield Program("trace_tree_" + name, (step,), fail_points.PROFILE, trace_fields.SUITE, i)
