"""The database must remain a separate argument through handle construction."""

from . import bulk_counts, stable_client
from .client import Call, ClientHistory
from .terms import Contains, Number, TextIncludes, ok, same_pattern

PREFIX = "driver-namespace_write_"
INVALID = "client.name_dot"
VALID = "client.name_collection"
CHECK = "client.name_alias"
TARGET = ("foo", "bar.coll")


def operation(via_db, collection, database, method, args, cmd, **out):
    req = {"api": "mongoc_collection_" + method, "collection": collection, "database": database,
           "checkNames": True, **args}
    expected = {"collectionName": collection, **out}
    if via_db:
        req["viaDatabase"] = True
        expected["databaseName"] = database
    if cmd is None:
        expected.update(events=[], success=False,
                        error=Contains({"invalidNamespace": True, "message": TextIncludes(('invalid: contains "."',))}))
        return Call((INVALID,), None, req, Contains(expected))
    name = next(iter(cmd))
    event = {"name": name, "database": database, "command": Contains(cmd)}
    expected.update(events=[event], success=True)
    return Call((VALID, "client.monitor"), name, req, Contains(expected, ("error",)))


def writes():
    db, coll = TARGET
    steps = []
    for via_db in (False, True):
        steps.append(operation(via_db, "coll", "foo.bar", "insert_one", {"document": {}}, None))
        steps.append(bulk_counts.command(CHECK, db, {"count": coll, "query": {}}, ok(n=Number(0, True))))
    for via_db in (False, True):
        doc = {"_id": int(via_db) + 1, "path": "database" if via_db else "client"}
        steps.append(operation(via_db, coll, db, "insert_one", {"document": doc},
                               {"insert": coll, "documents": [doc]},
                               reply=Contains({"insertedCount": 1, "insertedId": doc["_id"]})))
        steps.append(operation(via_db, coll, db, "find_with_opts", {"filter": doc},
                               {"find": coll, "filter": doc}, rows=[doc]))
    steps.append(bulk_counts.command(CHECK, db, {"count": coll, "query": {}}, ok(n=Number(2, True))))
    return ClientHistory(PREFIX + "dots", tuple(steps))


def histories():
    yield from stable_client.ordinary([writes()])


def registered(plan):
    return any(same_pattern(plan, p) for p in histories())
