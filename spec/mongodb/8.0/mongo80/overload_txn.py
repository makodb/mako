"""Adaptive retries inside one explicit C transaction."""

from copy import deepcopy
from dataclasses import replace

from . import overload
from .commit_programs import Commits, replace_event
from .terms import Contains, Kind, Labels, require


PREFIX = "transactions/unified/backpressure-retryable-"
SUITES = {"abort": "abortTransaction", "commit": "commitTransaction", "reads": "find", "writes": "insert"}
BODY = "client.overload_statement"
TERMINAL = "client.overload_terminal"
ABORT = "client.overload_abort"
COMMIT = "client.overload_commit"
RULES = frozenset((BODY, TERMINAL, ABORT, COMMIT))


def interrupt(step, fault):
    command = step.command
    actions, success = overload.schedule(fault, command, True, transaction=True)
    event, = step.expect.fields["events"]
    # These fixtures contain no network or other retryable-write failure.
    # Even on the commit path there is no write concern upgrade.
    events = [event] * (len(actions) + int(success))
    observed = {"events": events, "attemptEvents": overload.notifications(events, actions),
                "overloadApplied": actions}
    request = {**step.request, "overloadFaults": actions, "observeAttempts": True}
    terminal = command in ("commitTransaction", "abortTransaction")
    rules = (*step.rules, overload.EVENTS, TERMINAL if terminal else BODY)
    if success or command == "abortTransaction":
        result = Contains({**step.expect.fields, **observed}, step.expect.absent)
        if not success:
            rules += (ABORT,)
    else:
        error = actions[-1]["error"]
        fields = {"success": False, **observed}
        if command == "commitTransaction":
            rules = ("client.monitor", overload.EVENTS, TERMINAL, COMMIT)
            fields.update(reply=Contains(error), error=Contains({"invalidState": False, "message": Kind.NONEMPTY}))
        else:
            rules = ("client.monitor", overload.EVENTS, BODY, "client.txn_next")
            fields["error"] = Contains({"domain": "server", "code": 112, "message": Kind.NONEMPTY})
            if command == "find":
                fields.update(rows=[], errorReply=Contains(error))
            else:
                labels = Labels(tuple(error["errorLabels"]), ("RetryableWriteError",))
                fields.update(reply=Contains({"errorLabels": labels}))
        result = Contains(fields)
    return replace(step, rules=rules, request=request, expect=result), success


def compile_program(row):
    suite, steps = row["suite"], row["steps"]
    require(suite in SUITES and steps[0]["name"] == "startTransaction"
            and steps[-1]["name"] in ("abortTransaction", "commitTransaction"), "one transaction")
    c = Commits(row["testIndex"], True, prefix="overload_" + suite)
    offsets = []
    for i, op in enumerate(steps):
        args, name = op["arguments"], op["name"]
        prior = deepcopy(c.data)
        if i == 0:
            require(args == {}, "default transaction")
            c.begin(w=None)
        elif i == len(steps) - 1:
            require(args == {}, "default transaction completion")
            c.terminal(name == "commitTransaction")
            step = c.calls.pop()
            base = step.expect.fields["events"][0]["command"]
            other = "abortTransaction" if name == "commitTransaction" else "commitTransaction"
            c.calls.append(replace_event(step, Contains(base.fields, (*base.absent, other))))
        elif name == "insertOne":
            require(set(args) == {"document"}, "one transactional insert")
            c.insert([args["document"]])
            step = c.calls.pop()
            base = step.expect.fields["events"][0]["command"]
            c.calls.append(replace_event(step, Contains({**base.fields, "ordered": True}, base.absent)))
        else:
            require(name == "find" and args == {"filter": {}}, "one transactional read")
            c.find({})
        if i == row["position"]:
            require(c.calls[-1].command == SUITES[suite], "one designated transaction command")
            c.calls[-1], admitted = interrupt(c.calls[-1], row["fault"])
            if not admitted:
                c.data = c.before if i == len(steps) - 1 else prior
        offsets.append(len(c.calls) - 1)
        c.inspect()
    require(any("overloadFaults" in s.request for s in c.calls), "one fault required")
    c.end()
    c.find({}, sort={"_id": 1})
    return replace(c.finish(), retry_writes=True, retry_reads=True), offsets
