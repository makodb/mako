"""A missing acknowledgment mode on an initialized replica differs from a malformed concern."""

from dataclasses import replace

from . import concern_options as wc
from .terms import Contains, Kind, Number, require

SUITE = "named-concerns"
MISSING = {"w": "invalid"}


def unknown(reply, mode):
    require(type(reply) is Contains and "writeConcernError" in reply.absent
            and reply.fields.get("ok") == Number(1), "applied command before acknowledgment")
    concern = Contains({"w": mode, "provenance": "clientSupplied"})
    info = Contains({"writeConcern": concern}, ("wtimeout",))
    problem = Contains({"code": Number(79, True), "codeName": "UnknownReplWriteConcern",
                        "errmsg": Kind.NONEMPTY, "errInfo": info})
    absent = tuple(k for k in reply.absent if k != "writeConcernError")
    return Contains({**reply.fields, "writeConcernError": problem}, absent)


def direct(action, missing):
    require(action in wc.ACTIONS and type(missing) is bool, "named replica concern")
    label = "mode_" + ("unknown_" if missing else "majority_") + action
    plan, index, _ = wc.fixture(action, label, replica_set=True)
    write = plan.steps[index]
    rule, concern = ("mode.unknown", MISSING) if missing else ("mode.majority", wc.MAJORITY)
    expected = unknown(write.expect, concern["w"]) if missing else write.expect
    cmd = replace(write, rules=(*write.rules, rule), request=wc.add(write.request, concern), expect=expected)
    return replace(plan, steps=(*plan.steps[:index], cmd, *plan.steps[index + 1:]), profile="replica")


def replays():
    return tuple(direct("applyOps", missing) for missing in (False, True))


def histories():
    for action in wc.ACTIONS:
        yield direct(action, False)
        yield direct(action, True)
