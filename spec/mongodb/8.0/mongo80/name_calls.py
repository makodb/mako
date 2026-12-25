"""Validation before cursor iteration and command dispatch in libmongoc."""

from . import stable_client
from .client import Call, ClientHistory
from .terms import Contains, TextIncludes, same_pattern

PREFIX = "driver-namespace_call_"
CURSOR = "client.name_cursor"
DOTTED = "client.name_lazy"
COMMAND = "client.name_backstop"
RENAME = "client.name_rename"
GRID = "client.name_legacy"
RULES = (CURSOR, DOTTED, COMMAND, RENAME, GRID)
BAD = "db.bad"
CURSORS = ("collection_find_with_opts", "collection_aggregate", "collection_find_indexes_with_opts",
           "database_aggregate", "database_find_collections_with_opts")


def call(method, rule, database=BAD, collection="coll", **fields):
    request = {"api": "mongoc_" + method, "inspectNamespace": True, "database": database, **fields}
    expected = {"events": [], "databaseName": database}
    if method.startswith("collection_"):
        request["collection"] = expected["collectionName"] = collection
    if method in CURSORS:
        expected["cursorCreated"] = True
    if method == "collection_watch":
        expected["streamCreated"] = True
    good = rule == DOTTED
    expected["success"] = good
    if not good:
        expected["error"] = {"invalidNamespace": True, "message": TextIncludes(('invalid: contains "."',))}
    return Call((rule,), None, request, Contains(expected, ("error",) if good else ()))


def histories():
    cursors = [call("collection_find_with_opts", DOTTED, "db", "coll.with.dots")]
    cursors.extend(call(api, CURSOR) for api in CURSORS)
    commands = [call(owner + "_command_simple", COMMAND, command={"ping": 1})
                for owner in ("client", "database")]
    commands.extend([call("collection_insert_one", COMMAND, document={"_id": 1}),
                     call("collection_drop", COMMAND), call("collection_watch", COMMAND),
                     call("collection_rename", RENAME, "db", toDatabase=BAD, toCollection="coll"),
                     call("client_get_gridfs", GRID, prefix="fs")])
    yield from stable_client.ordinary([ClientHistory(PREFIX + "cursors", tuple(cursors)),
                                       ClientHistory(PREFIX + "commands", tuple(commands))])


def registered(plan):
    return any(same_pattern(plan, p) for p in histories())
