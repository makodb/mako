"""Collection and database lifecycle calls with live, foreign and retired options."""

from dataclasses import replace

from . import session_catalog, session_methods, stable_client
from .client import event
from .terms import DifferentFrom, Kind, Ref, require, same_pattern


SUITE = "session-namespaces"
PREFIX = "driver-session_namespace_"
PAIR = "client.session_namespace_pair"
FIXTURE = "client.session_namespace_state"
CREATE = "database_create_collection"
DROP = "collection_drop_with_opts"
RENAME = "collection_rename_with_opts"
REMOVE = "database_drop_with_opts"
METHODS = (CREATE, DROP, RENAME, REMOVE)
DATABASES = ("catalog_session_first", "catalog_session_second")


def record(c, api, database, command, *, setup=False, args=None, **result):
    inputs = {"database": database, **(args or {})}
    c.record(api, FIXTURE if setup else PAIR, command, args=inputs, **result)
    step = c.calls.pop()
    start, = step.expect.fields["events"]
    dest = "admin" if api in (RENAME, "client_find_databases_with_opts") else database
    fields = {**step.expect.fields, "events": [{**start, "database": dest}]}
    return replace(step, expect=replace(step.expect, fields=fields))


def apply(c, method, db, explicit):
    if method == CREATE:
        step = record(c, method, db, {"create": c.collection}, name=c.collection)
    elif method == DROP:
        step = record(c, method, db, {"drop": c.collection})
    elif method == REMOVE:
        step = record(c, method, db, {"dropDatabase": 1}, args={"sessionDatabase": True})
    else:
        target = c.collection + "_renamed"
        args = {"newName": target, "dropTarget": False}
        cmd = {"renameCollection": db + "." + c.collection, "to": db + "." + target}
        step = record(c, method, db, cmd, args=args, name=target, rows=[])
    step = session_catalog.argument(c, step, explicit, rule=PAIR)
    if method == RENAME:
        # The adapter reads the renamed handle with a separate implicit operation.
        owner = Ref(c.active.name, Kind.UUID4)
        read = event({"find": target, "filter": {}, "lsid": {"id": DifferentFrom(owner)}})
        starts = [*step.expect.fields["events"], read]
        step = replace(step, expect=replace(step.expect, fields={**step.expect.fields, "events": starts}))
    return step


def check_name(c, name, exists):
    opts = {"filter": {"name": name}, "nameOnly": True}
    rows = [{"name": name, "type": "collection"}] if exists else []
    c.calls.append(record(c, "database_find_collections_with_opts", "contract", {"listCollections": 1, **opts},
                          args={"opts": opts}, rows=rows, setup=True))


def history(method):
    require(method in METHODS, "session namespace helper")
    c = session_catalog.Catalog("session_namespace_" + method)
    names = [(db if method == REMOVE else "contract", c.collection + "_" + str(i))
             for i, db in enumerate(DATABASES)]
    if method != CREATE:
        for db, name in names:
            c.collection = name
            c.calls.append(record(c, CREATE, db, {"create": c.collection}, name=c.collection, setup=True))
    session_methods.begin(c)
    for i, (db, name) in enumerate(names):
        c.collection = name
        c.calls.append(apply(c, method, db, not i))
    explicit = c.calls[-2]
    c.calls.append(session_methods.rejected(explicit, True))
    c.end()
    c.calls.append(session_methods.rejected(explicit, False))
    for db, name in names:
        if method == REMOVE:
            opts = {"filter": {"name": db}, "nameOnly": True}
            c.calls.append(record(c, "client_find_databases_with_opts", "admin", {"listDatabases": 1, **opts},
                                  args={"opts": opts}, rows=[], setup=True))
        else:
            check_name(c, name, method == CREATE)
            if method == RENAME:
                check_name(c, name + "_renamed", True)
    return next(stable_client.ordinary([c.finish()]))


def histories():
    for method in METHODS:
        yield history(method)


def registered(plan):
    method = plan.name.removeprefix(PREFIX)
    return method in METHODS and same_pattern(history(method), plan)
