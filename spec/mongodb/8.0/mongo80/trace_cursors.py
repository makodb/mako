"""Trace caller-driven getMore, internal draining, cursor id propagation and early close."""

from . import fail_points, server_faults, server_retries, trace_prose as prose, trace_samples as spans
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, require


SUITE = "trace-cursors"
GATHER = 23
ITERATE = 24
CLOSE = 25
TRIALS = {"gather": (GATHER, "internal"), "driven": (ITERATE, "perCall"),
          "finish": (ITERATE, "finished"), "command_ids": (ITERATE, "commandIds"),
          "operation_ids": (ITERATE, "operationIds"), "types": (ITERATE, "typed"),
          "close": (CLOSE, "noKillId"),
          "sent": (ITERATE, "continuationIds"), "sent_type": (ITERATE, "continuationTypes"),
          "error": (ITERATE, "failedEnd")}


def history(name):
    mode, predicate = TRIALS[name]
    req = {"observer": "java", "case": mode, "database": prose.DB, "collection": prose.COLLECTION,
           "registry": True, "action": "cursor_" + name, "environment": {}, "batchSize": 2,
           "host": "caller-scope", "documents": [{"_id": i} for i in range(5)]}
    commands = ["find", "killCursors"] if mode == CLOSE else ["find", "getMore", "getMore"]
    expect = {"result": "ok", "commands": commands, "count": 1 if mode == CLOSE else 5,
              "exchange": True, predicate: True}
    if name == "error":
        req.update(install=server_retries.fail("getMore", errorCode=2), off=server_faults.OFF)
        expect.update(commands=["find", "getMore"], result="server", faults=1, count=2)
    step = Check(commands[-1], req, ("client.span_cursor_" + name,), Contains(expect))
    return Program("trace_cursor_" + name, (step,), fail_points.PROFILE, SUITE, tuple(TRIALS).index(name))


def histories():
    return [history(name) for name in TRIALS]


def measure(name, sample):
    require(name in TRIALS, "registered trace cursor")
    rows = sample["spans"]
    facts = spans.measure("registered", sample)
    facts["count"] = sample.get("count")

    def group(attr, value):
        return [s for s in rows if s.get(attr) == value]

    host = spans.unique(group("name", "caller-scope"))
    find = spans.unique(group("db.operation.name", "find"))
    sent = spans.unique(group("db.command.name", "find"))
    first = sample.get("created")
    alive = type(first) is str and first.removeprefix("-").isdigit() and int(first) != 0
    if TRIALS[name][0] == CLOSE:
        facts["exchange"] = alive and sample.get("closed") == [first]
        kill = spans.unique(group("db.command.name", "killCursors"))
        operations = group("db.operation.name", "killCursors")
        facts["noKillId"] = bool(kill and all("db.mongodb.cursor_id" not in s for s in [kill, *operations]))
        return facts

    if name == "error":
        # Check the failed read separately from any internal cursor cleanup.
        facts["commands"] = [c for c in facts["commands"] if c != "killCursors"]
        facts["exchange"] = alive and sample.get("requested") == [first] and sample.get("returned") == []
        op = spans.unique(group("db.operation.name", "getMore"))
        cmd = spans.unique(group("db.command.name", "getMore"))
        facts["failedEnd"] = (spans.child(cmd, op) and spans.child(op, host)
                              and sample.get("beforeClose") == 1 and op.get("error.type") == sample["result"])
        return facts
    facts["exchange"] = (alive and sample.get("requested") == [first, first]
                         and sample.get("returned") == [first, "0"])
    ops = group("db.operation.name", "getMore")
    cmds = group("db.command.name", "getMore")
    pair = spans.child(sent, find) and spans.child(find, host) and len(cmds) == 2
    facts["internal"] = pair and not ops and all(spans.child(c, find) for c in cmds)
    label = "getMore " + prose.DB + "." + prose.COLLECTION
    facts["perCall"] = (pair and len(ops) == 2 and all(
        op["name"] == label and spans.child(op, host) and spans.child(c, op) for op, c in zip(ops, cmds)))
    # The Java exporter is synchronous. The count is sampled just after
    # the first next() from each batch, while the cursor is still in scope.
    facts["finished"] = sample.get("finished") == [[1, 0], [1, 1], [1, 2]]
    facts["continuationIds"] = len(cmds) == 2 and all(s.get("db.mongodb.cursor_id") == first for s in cmds)
    facts["continuationTypes"] = len(cmds) == 2 and all(s.get("cursorInt64") is True for s in cmds)
    facts["commandIds"] = facts["continuationIds"] and sent.get("db.mongodb.cursor_id") == first
    facts["operationIds"] = len(ops) == 2 and all(s.get("db.mongodb.cursor_id") == first for s in [find, *ops])
    facts["typed"] = facts["continuationTypes"] and sent.get("cursorInt64") is True
    return facts
