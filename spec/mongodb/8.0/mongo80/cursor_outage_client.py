"""A public C cursor on a populated router after a controlled owner loss."""

from dataclasses import dataclass

from . import cursor_outage, owners, partitions, replica, router_options, stable_client
from .client import Call, Client, ClientHistory
from .terms import Bind, Contains, Kind, Long, Number, OneOf, Ref, Step, fail, ok, require


SUITE = "cursor-outage-client"
FLUSH, SELECT, READ, ERROR = ("client.partial_" + key for key in ("flush", "select", "read", "error"))
FIRST, RESUME = "client.partial_first", "client.partial_resume"
RULES = frozenset((FLUSH, SELECT, READ, ERROR, FIRST, RESUME))
ID = Ref("partialID", Kind.LIVE_CURSOR)


@dataclass(frozen=True)
class Program(ClientHistory):
    """Router setup, one direct fsync on the second owner, then a fresh application."""


@dataclass(frozen=True)
class Iteration(ClientHistory):
    """All cursor calls on a single router client across one owner interruption."""


def continuation(c, db, allow):
    ns = db + "." + c.collection
    ranges, _ = partitions.client_ranges()
    remaining = [doc for key, doc in sorted(c.data.items()) if key != -1]
    outcomes = []
    for reply in cursor_outage.continuations(ns, remaining, ranges, allow).choices:
        if "cursor" in reply.fields:
            rows = reply.fields["cursor"].fields["nextBatch"]
            observed = [{"name": "getMore", "reply": reply}]
            outcomes.append(Contains({"success": True, "rows": rows, "serverReplies": observed},
                                     ("errorReply", "message")))
        else:
            outcomes.append(Contains({"success": False, "rows": [], "serverReplies": [],
                                      "message": Kind.NONEMPTY, "errorReply": reply}))
    cmd = Contains({"getMore": ID, "collection": c.collection, "batchSize": Long(10)}, ("allowPartialResults",))
    event = {"name": "getMore", "database": db, "command": cmd}
    request = {"api": "mongoc_cursor_next", "observeServerReplies": True, "drainRemaining": True}
    result = Contains({"events": [event], "outcome": OneOf(tuple(outcomes))}, ("error",))
    return Call((RESUME, "client.monitor", "client.window_refresh"), "getMore", request, result)


def application(c, db, allow, late):
    collection = c.collection
    ns = db + "." + collection
    size = 1 if late else 2
    options = {"batchSize": size, "sort": {"_id": 1}, **router_options.option(allow)}
    fields = {"collection": collection, "database": db, "opts": options, "filter": {}, "keepCursor": True}
    find = {"find": collection, "filter": {}, **options, "batchSize": Number(size, True)}
    request = Contains(find, ("allowPartialResults",) if allow is None else ())
    more = Contains({"getMore": ID, "collection": collection, "batchSize": Long(2)}, ("allowPartialResults",))
    rows = [c.data[i] for i in (-1, 20, 35)]

    def local(api, rule, *, args=None, absent=(), **result):
        return Call((rule,), None, {"api": "mongoc_" + api, **(args or {})},
                    Contains({"events": [], **result}, ("error", *absent)))

    def next_row(key, cmd, batch, handle):
        started = {"name": key, "database": db, "command": cmd}
        answers = []
        fields = {"events": [started], "serverReplies": answers, "advanced": bool(batch)}
        if batch:
            field = "firstBatch" if key == "find" else "nextBatch"
            reply = ok(cursor=Contains({"ns": ns, "id": handle, field: batch, "partialResultsReturned": True}))
            answers.append({"name": key, "reply": reply})
            fields["row"] = batch[0]
        req = {"api": "mongoc_cursor_next", "observeServerReplies": True}
        rules = (READ if batch else ERROR, "client.monitor")
        return Call(rules, key, req, Contains(fields, ("error",) if batch else ("error", "row")))

    yield local("collection_find_with_opts", "client.window_open" if late else SELECT, args=fields, success=True)
    yield local("cursor_get_id", "client.window_id", id=Long(0))
    if late:
        first = cursor_outage.batch(ns, rows[:1], first=True, handle=ID)
        event = {"name": "find", "database": db, "command": request}
        seen = [{"name": "find", "reply": first}]
        req = {"api": "mongoc_cursor_next", "observeServerReplies": True}
        expected = Contains({"events": [event], "serverReplies": seen, "advanced": True, "row": rows[0]}, ("error",))
        yield Call((FIRST, "client.monitor"), "find", req, expected)
        yield local("cursor_get_id", "client.window_id", id=ID)
        yield local("cursor_set_batch_size", "client.window_size", args={"batchSize": 10})
        yield local("cursor_get_batch_size", "client.window_size", batchSize=Long(10))
        yield continuation(c, db, allow)
        return
    if allow:
        yield next_row("find", request, rows[:2], Bind(ID.name, ID.kind))
        yield local("cursor_get_id", "client.window_id", id=ID)
        yield local("cursor_next", "client.window_local", advanced=True, row=rows[1])
        yield next_row("getMore", more, rows[2:], Long(0))
        yield local("cursor_get_id", "client.window_id", id=Long(0))
        yield local("cursor_next", "client.window_local", advanced=False, absent=("row",))
        yield local("cursor_error_document", SELECT, failed=False, absent=("message",))
    else:
        yield next_row("find", request, [], None)
        yield local("cursor_error_document", SELECT, failed=True, message=Kind.NONEMPTY, reply=fail())
    yield local("cursor_destroy", SELECT)


def program(allow, *, late=False):
    require((allow is None or type(allow) is bool) and type(late) is bool, "one find permission and cut")
    mode = "default" if allow is None else "allow" if allow else "deny"
    c = Client("cursor_outage_" + ("late_" if late else "") + mode)
    db = "route_" + c.name
    calls = partitions.client_setup(c, db)
    # Three available rows give an unambiguous final getMore at size two.
    c.insert([partitions.row(35)])
    calls.extend(owners.in_database(c.calls, db))
    flush = Step(("outage.flush",), {"fsync": 1, "$db": "admin"}, ok())
    calls.extend(replica.simple_admin("flush", FLUSH, (flush,)).steps)
    calls.extend(application(c, db, allow, late))
    return Program("driver-" + c.name, tuple(calls), profile=replica.SHARDS)


def histories():
    return list(stable_client.ordinary(program(allow, late=late)
                                       for late in (False, True) for allow in (None, False, True)))


def between_calls(plan):
    return type(plan) is Iteration and RESUME in plan.steps[-1].rules


def segments(plan):
    index, = [i for i, step in enumerate(plan.steps) if FLUSH in step.rules]
    return (ClientHistory(plan.name, plan.steps[:index], profile=replica.SHARDS),
            ClientHistory(plan.name, plan.steps[index:index+1]),
            Iteration(plan.name, plan.steps[index+1:], profile=replica.SHARDS))
