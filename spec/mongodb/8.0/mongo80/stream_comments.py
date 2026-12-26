"""A watch comment belongs on the aggregate and on each continuation."""

from dataclasses import replace

from . import declared_any, stable_client, stream_deferred
from .stream_client import WatchClient
from .streams import Change
from .terms import require


RULE = "client.watch_typed_comment"
ABSENT = "client.watch_no_comment"


def history(scope, label, option):
    require(scope in stream_deferred.SCOPES and set(option) <= {"comment"}, "bounded watch comment")
    c = WatchClient("typed_" + scope + "_" + label)
    c.watch(scope=scope)
    for key in (1, 2):
        document = {"_id": key}
        c.insert([document])
        c.next(Change("insert", key, None, document))
    plan = c.finish()
    steps = []
    for step in plan.steps:
        if step.command not in ("aggregate", "getMore"):
            steps.append(step)
            continue
        original, = step.expect.fields["events"]
        command = original["command"]
        if option:
            command = replace(command, fields={**command.fields, **option})
        else:
            command = replace(command, absent=(*command.absent, "comment"))
        observed = {**original, "command": command}
        expect = replace(step.expect, fields={**step.expect.fields, "events": [observed]})
        request = step.request
        if step.command == "aggregate":
            request = {**request, "opts": {**request["opts"], **option}}
        steps.append(replace(step, rules=(*step.rules, RULE if option else ABSENT),
                             request=request, expect=expect))
    return replace(plan, steps=tuple(steps))


def histories():
    cases = [("absent", {}), *((key, {"comment": value}) for key, value in declared_any.values())]
    return stable_client.ordinary(history(scope, key, opts)
                                  for scope in stream_deferred.SCOPES for key, opts in cases)
