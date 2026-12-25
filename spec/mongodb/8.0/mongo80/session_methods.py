"""Session arguments, client ownership and saved options after disposal."""

from dataclasses import replace

from . import stable_client
from .client import Call
from .session_client import SessionClient
from .terms import Bag, Bind, Contains, DifferentFrom, Kind, Ref, TextIncludes, require, same_pattern


SUITE = "session-methods"
CLEANUP = "session-cleanup"
RETURNED = "client.session_method_returned"
PREFIX = "driver-session_method_"
PAIR = "client.session_method_pair"
FOREIGN = "client.session_method_foreign"
RELEASED = "client.session_method_expired"
OPTION = Ref("sessionOption", Kind.INT64)
CRUD = ("find_with_opts", "aggregate", "count_documents", "insert_one", "insert_many",
        "update_one", "update_many", "replace_one", "delete_one", "delete_many")


def application(c, method, index):
    require(method in CRUD and index in (1, 2), "session collection helper")
    row = {"_id": index}
    if method == "find_with_opts":
        c.find(row)
    elif method == "aggregate":
        c.aggregate([{"$match": row}])
    elif method == "count_documents":
        c.count(row)
    elif method.startswith("insert"):
        c.insert([row, {"_id": index + 2}] if method == "insert_many" else [row], many=method == "insert_many")
    elif method.startswith("update"):
        c.update(row, {"$inc": {"n": 1}}, many=method == "update_many")
    elif method == "replace_one":
        c.update(row, {**row, "replaced": True}, replace=True)
    else:
        c.delete(row, many=method == "delete_many")


def rejected(valid, foreign):
    # The only surviving application value is a copy made by session_append.
    request = dict(valid.request)
    require(request.pop("useSession", False) is True or request.get("opts", {}).get("sessionId") == OPTION,
            "explicit operation required")
    request["opts"] = {**request.get("opts", {}), "sessionId": OPTION}
    if foreign:
        request["clientSlot"] = 1
    error = Contains({"domain": "command", "invalidArgument": True, "message": TextIncludes(("Invalid sessionId",))})
    fields = {"success": False, "events": [], "error": error}
    return Call((FOREIGN if foreign else RELEASED,), valid.command, request, Contains(fields))


def begin(c):
    c.method("new", FOREIGN, {"clientSlot": 1})
    c.start(causalConsistency=False)
    c.method("session_append", "client.session_identity", {"input": {}},
             value={"sessionId": Bind(OPTION.name, OPTION.kind)})


def mark(step, explicit, owner, rule=PAIR, *, bind_implicit=None):
    event, = step.expect.fields["events"]
    body = event["command"]
    fields = dict(body.fields)
    if not explicit:
        # The original explicit session stays checked out on the same client.
        other = DifferentFrom(Ref(owner.name, Kind.UUID4))
        fields["lsid"] = {"id": Bind(bind_implicit or "methodImplicit", other)}
    command = Contains(fields, (*body.absent, "sessionId"))
    value = {**step.expect.fields, "events": [{**event, "command": command}]}
    return replace(step, rules=(*step.rules, rule), expect=replace(step.expect, fields=value))


def exercise(c, apply, api, rule):
    """Exercise one helper on two inputs, then reject a foreign and a stale option."""
    begin(c)
    owner = c.active
    apply(1)
    explicit = c.calls[-1] = mark(c.calls[-1], True, owner, rule)
    # Omit the argument while the session is still alive.
    c.active = None
    apply(2)
    c.calls[-1] = mark(c.calls[-1], False, owner, rule)
    c.active = owner
    require(explicit.request["api"] == c.calls[-1].request["api"] == api, "wrong helper")
    c.calls.append(rejected(explicit, True))
    c.end()
    c.calls.append(rejected(explicit, False))


def history(method):
    c = SessionClient("session_method_" + method)
    if not method.startswith("insert"):
        c.insert([{"_id": 1}, {"_id": 2}], many=True)
    exercise(c, lambda index: application(c, method, index), "mongoc_collection_" + method, PAIR)
    c.find({}, sort={"_id": 1})
    return finish(c.finish(), PAIR)


def histories():
    for method in CRUD:
        yield history(method)


def registered(plan):
    method = plan.name.removeprefix(PREFIX)
    return method in CRUD and same_pattern(history(method), plan)


def finish(plan, rule):
    """Both used sessions must be back in this healthy client's pool."""
    identifiers = [step.expect.fields["events"][0]["command"].fields["lsid"]["id"]
                   for step in plan.steps if rule in step.rules]
    owner, other = identifiers
    require(type(owner) is Ref and type(other) is Bind
            and other.kind == DifferentFrom(Ref(owner.name, Kind.UUID4)), "two different sessions required")
    ids = Bag([{"id": Ref(owner.name)}, {"id": Ref(other.name)}])
    cmd = Contains({"endSessions": ids}, ("lsid", "txnNumber", "sessionId"))
    event = {"name": "endSessions", "database": "admin", "command": cmd}
    result = Contains({"events": [event], "success": True}, ("error", "reply"))
    close = Call((RETURNED, "client.monitor"), "endSessions", {"api": "mongoc_client_destroy"}, result)
    return next(stable_client.ordinary([replace(plan, steps=(*plan.steps, close))]))


def families():
    from . import session_atomic, session_bulk, session_catalog, session_commands
    from . import session_gridfs, session_namespaces, session_watch
    return (session_atomic, session_bulk, session_catalog, session_commands,
            session_gridfs, session_namespaces, session_watch)


def prefixes():
    return (PREFIX, *(m.PREFIX for m in families()))


def selected(plan):
    from . import session_bulk, session_gridfs, session_namespaces, session_watch
    tags = {PAIR, FOREIGN, RELEASED, RETURNED, session_namespaces.FIXTURE, session_gridfs.HANDLES,
            session_watch.INVALID, session_bulk.INVALID, *(m.PAIR for m in families())}
    options = {"methodCommand", "sessionDatabase", "sessionLookup", "sessionWatch"}
    return plan.name.startswith(prefixes()) or any(
        tags.intersection(s.rules) or options.intersection(s.request)
        for s in plan.steps)


def approved(plan):
    return registered(plan) or any(m.registered(plan) for m in families())
