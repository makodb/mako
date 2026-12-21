"""Preparation, conflict detection, cancellation and conversion of one existing index."""

from .client import Call, ClientHistory, simple_commands
from .model import Model
from .terms import Contains, Kind, Number, require

NAME = "by_code"
KEY = {"code": 1}
TARGET = {"name": NAME}
PATTERN = {"keyPattern": KEY}


def populated(label, values):
    model = Model("unique_" + label, "items", "catalog_unique_" + label)
    rows = [{"_id": i, "code": v} for i, v in enumerate(values, 1)]
    model.issue({"insert": model.collection, "documents": rows})
    model.issue({"createIndexes": model.collection, "indexes": [{"name": NAME, "key": KEY}]})
    return model


def modify(m, locator=TARGET, *, trial=False, **change):
    extra = {"dryRun": True} if trial else {}
    m.issue({"collMod": m.collection, "index": {**locator, **change}, **extra,
             "writeConcern": {"w": 1}, "comment": {"sequence": len(m.steps)}})


def read(m):
    m.issue({"find": m.collection, "sort": {"_id": 1}})


def insert(m, identity, value):
    m.issue({"insert": m.collection, "documents": [{"_id": identity, "code": value}]})


def convert(label="convert"):
    m = populated(label, [10, 20, 30])
    modify(m, PATTERN, prepareUnique=True)
    modify(m, trial=True, unique=True)
    modify(m, PATTERN, unique=True)
    m.issue({"listIndexes": m.collection})
    insert(m, 4, 20)
    insert(m, 5, 40)
    read(m)
    return m.finish()


def conflicts():
    m = populated("groups", [10, 20, 20, 30, 10, 20])
    modify(m, prepareUnique=True)
    insert(m, 7, 10)
    m.issue({"update": m.collection, "updates": [{"q": {"_id": 4}, "u": {"$set": {"code": 20}}}]})
    read(m)
    modify(m, PATTERN, unique=True, trial=True)
    modify(m, unique=True)
    read(m)
    m.issue({"delete": m.collection, "deletes": [{"q": {"_id": 5}, "limit": 1}]})
    modify(m, unique=True, trial=True)
    m.issue({"update": m.collection, "updates": [{"q": {"_id": k}, "u": {"$set": {"code": k}}}
                                                  for k in (3, 6)]})
    modify(m, unique=True, trial=True)
    modify(m, unique=True)
    insert(m, 7, 20)
    read(m)
    return m.finish()


def cancel():
    m = populated("cancel", [1, 2])
    modify(m, unique=True)
    modify(m, PATTERN, prepareUnique=True, hidden=True)
    insert(m, 3, 1)
    modify(m, prepareUnique=True)
    modify(m, unique=False)
    insert(m, 4, 2)
    modify(m, PATTERN, prepareUnique=False)
    insert(m, 4, 2)
    read(m)
    return m.finish()


def dry():
    m = populated("trial", [1, 2])
    modify(m, prepareUnique=True)
    modify(m, PATTERN, unique=True, trial=True)
    insert(m, 3, 1)
    modify(m, prepareUnique=False)
    insert(m, 3, 1)
    read(m)
    return m.finish()


def histories():
    return [convert(), conflicts(), cancel(), dry()]


def recovery():
    m = populated("restart", [1, 2, 1])
    modify(m, prepareUnique=True)
    for prepared in (True, False):
        m.issue({"fsync": 1, "lock": False})
        m.issue({"find": m.collection, "sort": {"_id": 1}}, reopen_before=True)
        if prepared:
            insert(m, 4, 2)
            modify(m, PATTERN, unique=True, trial=True)
            m.issue({"delete": m.collection, "deletes": [{"q": {"_id": 3}, "limit": 1}]})
            modify(m, PATTERN, unique=True)
        else:
            m.issue({"listIndexes": m.collection})
            insert(m, 4, 2)
            insert(m, 5, 3)
            read(m)
    return m.finish()


def client():
    m = populated("driver", [3, 4])
    modify(m, unique=True)
    modify(m, PATTERN, prepareUnique=True)
    modify(m, trial=True, unique=True)
    modify(m, unique=True)
    m.issue({"listIndexes": m.collection})
    insert(m, 3, 3)
    read(m)
    calls = []
    for w in (1, 2):
        local = {"api": "mongoc_write_concern_append", "w": w}
        expected = {"success": True, "options": {"writeConcern": {"w": w}}, "events": []}
        calls.append(Call(("client.concern_append",), None, local, Contains(expected)))
    for step in m.steps:
        if step.command != "collMod":
            calls.extend(simple_commands("setup", "client.convert_read", [step]).steps)
            continue
        command = dict(step.request)
        database = command.pop("$db")
        wc = command.pop("writeConcern")
        require(wc == {"w": 1}, "explicit acknowledged write")
        request = {"api": "mongoc_client_write_command_with_opts", "command": command,
                   "database": database, "w": wc["w"]}
        event = {"name": "collMod", "database": database,
                 "command": Contains({**command, "writeConcern": wc}, ("w", "readConcern", "$readPreference"))}
        success = step.expect.fields["ok"] == Number(1)
        expected = {"events": [event], "reply": step.expect, "success": success}
        if not success:
            expected["error"] = Kind.NONEMPTY
        calls.append(Call(("client.convert_index", "client.monitor"), "collMod", request,
                          Contains(expected, ("error",) if success else ())))
    return ClientHistory("driver-unique_conversion", tuple(calls))
