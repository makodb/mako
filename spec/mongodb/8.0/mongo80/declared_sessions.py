"""Release types for bounded logical session selectors on a private replica."""

from dataclasses import replace

from . import child_sessions, session_context, sessions
from .histories import seed
from .operator_trials import WIRE, failure
from .option_pairs import malformed, monitored
from .terms import Binary, Step, ok, require


SUITE = "declaration-sessions"
PREFIX = "typed_session_"
PATTERNS = sessions.PATTERNS
DIRECT = session_context.DIRECT
MANAGE = ("endSessions", "refreshSessions", "killSessions")
ID_FIELDS = ("id", "uid", "txnNumber", "txnUUID")
CHILD = ("txnNumber", "txnUUID")
UNUSED_UID = Binary(bytes(range(32)))


def fields():
    for command in MANAGE:
        for field in ("", *ID_FIELDS):
            yield command, field
    for field in ("", "db", "user"):
        yield DIRECT, field
    for field in ("", "lsid", *("lsid." + key for key in ID_FIELDS), "uid",
                  "users", "users[].user", "users[].db", "roles", "roles[].role", "roles[].db"):
        yield PATTERNS, field


def key(command, field):
    return command + "[]." + field if field else command


def selector(command, field, sid):
    require((command, field) in fields(), "bounded session selector")
    if command == DIRECT:
        return dict(session_context.USER)
    target = {"id": sid, "uid": sessions.ANONYMOUS}
    leaf = field.split(".")[-1]
    if leaf in CHILD:
        target.update(child_sessions.BOTH if leaf == "txnNumber" else child_sessions.CHILD)
    if command != PATTERNS:
        return target
    if field == "uid":
        return {"uid": UNUSED_UID}
    pattern = {"lsid": target}
    if field.startswith("users"):
        pattern["users"] = [session_context.USER]
    elif field.startswith("roles"):
        pattern["roles"] = [session_context.ROLE]
    return pattern


def wrong(command, field, control):
    path = key(command, field)
    bad = malformed(control, path)
    leaf = field.split(".")[-1]
    if leaf == "uid":
        row, = bad[command]
        row.get("lsid", row)["uid"] = "invalid"
    syntax = not (leaf in CHILD or leaf == "uid" and (field != "uid" or command != PATTERNS))
    return Step((*WIRE, "declaration.session_type"), bad, failure(None), invalid_type=path if syntax else None)


def history(command, field, *, driver, missing=None):
    label = PREFIX + command + "_" + (field.replace("[].", "_").replace(".", "_") or "array")
    if missing is not None:
        require((command, field) == (PATTERNS, "lsid") and missing in ("empty", "owner_only"),
                "bounded missing parent identity")
        label += "_" + missing
    session = sessions.Sessions(("c_" if driver else "w_") + label)
    m, owner = session.model, session.start()
    rows = seed()
    setup = {"insert": session.collection, "documents": rows}
    query = {"find": session.collection, "sort": {"_id": 1}}
    if driver:
        m.issue(setup)
    else:
        session.issue(setup, owner)
        cursor = session.issue({**query, "batchSize": 1}, owner)
    control = {command: [selector(command, field, owner)], "$db": "admin"}
    if missing is None:
        m.steps.append(wrong(command, field, control))
    else:
        incomplete = {} if missing == "empty" else {"uid": sessions.ANONYMOUS}
        request = {**control, command: [{"lsid": incomplete}]}
        m.steps.append(Step((*WIRE, "declaration.parent_id"), request, failure(40414)))
    if driver:
        m.issue(query)
    else:
        session.issue({"getMore": cursor, "collection": session.collection}, owner)
    child = field.split(".")[-1] in CHILD
    denied = child and command != "refreshSessions"
    result = failure(72) if denied else ok()
    rule = "declaration.session_child" if child else "declaration.session_parent"
    m.steps.append(Step((*WIRE, rule), control, result))
    m.issue(query)
    if denied:
        # An optional transaction number on a child cannot name a
        # parent by itself. Remove the entire child identity.
        parent = selector(command, "lsid" if command == PATTERNS else "id", owner)
        body = {command: [parent], "$db": "admin"}
        m.steps.append(Step((*WIRE, "declaration.session_parent"), body, ok()))
        m.issue(query)
    if command == "endSessions":
        session.active.remove(owner)
    else:
        session.manage("endSessions", owner)
    return replace(session.finish(), name=label)


def independent(plan, index):
    # The observed UUID and any live cursor must have been bound.
    minimum = 3 if plan.name.startswith("driver-") else 4
    return index >= minimum


def typed(*, driver):
    for command, field in fields():
        plan = history(command, field, driver=driver)
        yield monitored(plan, "client.declared_sessions") if driver else plan


def histories(*, driver):
    yield from typed(driver=driver)
    for missing in ("empty", "owner_only"):
        plan = history(PATTERNS, "lsid", driver=driver, missing=missing)
        yield monitored(plan, "client.declared_sessions") if driver else plan
