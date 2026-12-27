"""Session prose 12 and 13 on a single-threaded client and its child."""

from dataclasses import replace

from . import client_lifetime, stable_client
from .client import ComparedCall
from .session_client import SessionClient
from .terms import Contains, DifferentFrom, Kind, Ref, require, same_pattern


SUITE = "session-fork"
PREFIX = "driver-fork_session_"
POOLED = "client.session_fork_returned"
ACTIVE = "client.session_fork_checked"
REUSE = "client.session_fork_reuse"
PRUNE = "client.session_fork_prune"


def history(checked, used):
    require(type(checked) is bool and type(used) is bool, "fork schedule flags")
    mode = "checked" if checked else "returned"
    c = SessionClient("fork_session_" + mode + ("_used" if used else "_unused"))
    c.start()
    original = Ref(c.active.name, Kind.UUID4)
    initial = c.calls.pop()
    c.calls.append(replace(initial, request={**initial.request, "forkIdentity": True},
                           expect=replace(initial.expect, fields={**initial.expect.fields, "matches": {}})))
    if used:
        client_lifetime.ping(c)
    if not checked:
        c.end()
    # The child never returns an inherited active session to its new pool.
    c.method("reset", ACTIVE if checked else POOLED, {"forkSession": mode},
             child={"destroyedInherited": checked, "commands": 0, "lsid": {"id": DifferentFrom(original)}})
    if checked:
        c.end()

    c.method("start_session", "client.session_start")
    c.active = original
    c.method("session_get_lsid", REUSE, {"forkIdentity": True}, lsid={"id": original}, matches={"A": True})
    if used:
        client_lifetime.ping(c)
    else:
        comparison = Contains({"success": True, "lsid": {"id": Kind.UUID4},
                               "matches": {"A": False}, "events": []}, ("error",))
        c.calls[-1] = ComparedCall.alongside(c.calls[-1], PRUNE, comparison)
    c.end()
    return next(stable_client.ordinary([c.finish()]))


def histories():
    for checked in (False, True):
        for used in (False, True):
            yield history(checked, used)


def registered(plan):
    return any(plan.name == p.name and same_pattern(plan, p) for p in histories())


def independent(plan, index):
    # With an unused session only a void destroy follows the second getter.
    return (index == len(plan.steps) - 1 and type(plan.steps[index - 1]) is ComparedCall
            and plan.steps[index - 1].review.rule == PRUNE and registered(plan))
