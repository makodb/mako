"""Separate operation and command trace failures with a clean retry and a sensitive command."""

from . import fail_points, trace_prose as prose, trace_samples as spans
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, require


SUITE = "trace-errors"
ACCOUNT = "trace_observer"
MARKER = "private-observer-field"
TRIALS = {
    "retry_clean": ("retry", "find", {"noCarry": True}),
    "retry_first": ("retry", "find", {"firstStatus": "91", "firstError": "91"}),
    "server_code": ("server", "find", {"firstStatus": "2", "firstError": "2"}),
    "server_app": ("server", "find", {"operationType": True}),
    "server_record": ("server", "find", {"recorded": True}),
    "network_command": ("network", "find", {"firstStatus": None, "commandType": True}),
    "network_app": ("network", "find", {"operationType": True}),
    "network_record": ("network", "find", {"recorded": True}),
    "sensitive": ("private", "updateUser", {"redacted": True, "noCommandSpan": True, "noMarker": True}),
}


def history(name):
    scenario, command, extra = TRIALS[name]
    action = "error_" + name
    if scenario == "private":
        req = {"observer": "java", "case": 22, "database": prose.DB, "collection": prose.COLLECTION,
               "registry": True, "payload": True, "environment": {}, "account": ACCOUNT, "marker": MARKER}
        expected = {"commands": ["find", "updateUser"], "result": "ok", "stored": True, "enabled": True}
    else:
        source = prose.history(scenario).steps[0]
        req = source.request
        expected = {"commands": source.expect.fields["commands"], "result": source.expect.fields["result"],
                    "faults": 1, "nested": True, "failedEvent": True}
    step = Check(command, {**req, "action": action}, ("client.span_" + name,), Contains({**expected, **extra}))
    return Program("trace_" + action, (step,), fail_points.PROFILE, SUITE, tuple(TRIALS).index(name))


def histories():
    return [history(name) for name in TRIALS]


def measure(name, sample):
    require(name in TRIALS, "registered tracing failure")
    scenario = TRIALS[name][0]
    rows = sample["spans"]
    # Use the existing outcome and identity checks, independently of the new predicates.
    base = spans.measure(scenario if scenario != "private" else "registered", sample)
    facts = {"result": base["result"], "commands": base["commands"]}
    op = spans.unique([s for s in rows if s.get("db.operation.name") == "find"])
    attempts = [s for s in rows if s.get("db.command.name") == "find"]
    if scenario == "private":
        find = spans.unique(attempts)
        facts.update(enabled=spans.child(find, op) and find.get("payload", False),
                     redacted=sample.get("hiddenStart") is True and sample.get("hiddenReply") is True,
                     noMarker=sample.get("containsMarker") is False,
                     noCommandSpan=not any(s.get("db.command.name") == "updateUser"
                                           or s["name"] == "updateUser" for s in rows))
        return facts
    command, last = (attempts[0], attempts[-1]) if attempts else ({}, {})
    events = sample.get("failedTypes", [])
    event = events[0] if len(events) == 1 else ""
    fields = {"error.type", "exception.type", "eventType", "db.response.status_code"}
    facts.update(nested=len(attempts) == (2 if scenario == "retry" else 1)
                 and all(spans.child(c, op) for c in attempts),
                 failedEvent=bool(event), firstError=command.get("error.type"),
                 firstStatus=command.get("db.response.status_code"),
                 commandType=command.get("error.type") == event,
                 operationType=op.get("error.type") == sample["result"],
                 recorded=all(s.get("eventType", s.get("exception.type")) == kind
                              and s.get("message") and s.get("stack") for s, kind in
                              ((command, event), (op, sample["result"]))),
                 noCarry=all(fields.isdisjoint(s) for s in (op, last)))
    return facts
