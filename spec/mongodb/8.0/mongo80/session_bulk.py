"""Session ownership on bulk construction, appending and dispatch."""

from dataclasses import replace

from . import collection_bulk as bulk, descriptions, session_methods, stable_client
from .client import Call
from .session_client import SessionClient
from .terms import Bind, Contains, DifferentFrom, Kind, Long, Ref, TextIncludes, require, same_pattern


SUITE = "session-bulk"
PREFIX = "driver-cb_session_bulk_"
PAIR = "client.session_bulk_pair"
INVALID = "client.session_bulk_invalid"
METHODS = ("constructor", "set_session", "set_client")


def options(create):
    return replace(create, request={**create.request, "opts": {
        **create.request["opts"], "sessionId": session_methods.OPTION}})


def operations(b, index):
    match = {"_id": index}
    b.append("insert", doc=match, opts={})
    b.append("update_one", match, {"$set": {"x": 1}}, opts={})
    b.append("remove_one", match, opts={})


def tag_dispatch(call, explicit, owner):
    starts = []
    for e in call.expect.fields["events"]:
        cmd = e["command"]
        value = owner
        if not explicit:
            value = Ref("implicitBulk")
            if not starts:
                value = Bind(value.name, DifferentFrom(Ref(owner.name, Kind.UUID4)))
        body = Contains({**cmd.fields, "lsid": {"id": value}}, (*cmd.absent, "sessionId"))
        starts.append({**e, "command": body})
    require([e["name"] for e in starts] == ["insert", "update", "delete"], "mixed bulk")
    expect = replace(call.expect, fields={**call.expect.fields, "events": starts})
    return replace(call, rules=(*call.rules, PAIR), expect=expect)


def execute(c, method, explicit):
    b = bulk.CollectionBulk("session_bulk_" + method, direct=method != "constructor")
    # Reuse one server description for both handles.
    selection = descriptions.select_id(write=True)
    require(b.collection == c.collection and b.calls[:len(selection)] == selection, "bulk selection")
    del b.calls[:len(selection)]
    if explicit:
        b.active = c.active
        if method == "constructor":
            b.calls[0] = options(b.calls[0])
        else:
            b.record("set_client_session", "batch")
            setter = b.calls.pop()
            # Either bind the client after the session or set the session
            # on the fully configured bulk operation from that same client.
            b.calls.insert(1 if method == "set_client" else len(b.calls), setter)
    b.data = c.data
    operations(b, 1 if explicit else 2)
    at = len(b.calls)
    b.dispatch()
    b.calls[at] = tag_dispatch(b.calls[at], explicit, c.active)
    b.record("destroy", "batch")
    c.calls.extend(b.calls)


def invalid(c, foreign):
    b = bulk.CollectionBulk("session_bulk_constructor")
    b.calls = [options(next(s for s in b.calls if s.request["api"] == bulk.CREATE))]
    operations(b, 3)
    b.record("execute", "batch")
    b.record("destroy", "batch")
    for step in b.calls:
        api = step.request["api"]
        expected = {"events": []}
        if api == bulk.CREATE:
            expected["created"] = True
        elif api != bulk.PREFIX + "destroy":
            expected.update(invalidArgument=True, message=TextIncludes(("Invalid sessionId",)))
            if api == bulk.PREFIX + "execute":
                expected.update(server=Long(0), reply={})
            else:
                expected["queued"] = False
        request = {**step.request, "clientSlot": 1} if foreign else step.request
        c.calls.append(Call((INVALID,), None, request, Contains(expected)))


def history(method):
    require(method in METHODS, "session bulk method")
    c = SessionClient("cb_session_bulk_" + method)
    c.calls.extend(descriptions.select_id(write=True))
    if method == "constructor":
        session_methods.begin(c)
    else:
        c.start(causalConsistency=False)
    execute(c, method, True)
    execute(c, method, False)
    if method == "constructor":
        invalid(c, True)
    c.end()
    if method == "constructor":
        invalid(c, False)
    c.find({}, sort={"_id": 1})
    return next(stable_client.ordinary([c.finish()]))


def histories():
    for method in METHODS:
        yield history(method)


def registered(plan):
    method = plan.name.removeprefix(PREFIX)
    return method in METHODS and same_pattern(history(method), plan)
