"""Catalog transitions that have already taken effect when acknowledgement fails."""

from dataclasses import replace

from . import concern_errors as failures
from .catalog_client import CatalogClient
from .terms import Contains, require


DATABASE = "contract"
DISPOSABLE = "contract_ack_disposable"
COLLECTIONS = "db-coll-management"
INDEXES = "index-management"
CATALOG = "client.concern_catalog"
INDEX = "client.concern_index"
SETUP = "client.concern_setup"
WILDCARD = "client.concern_wildcard"
RULES = frozenset((CATALOG, INDEX, SETUP, WILDCARD))


def route(c, db):
    step = c.calls.pop()
    event, = step.expect.fields["events"]
    fields = {**step.expect.fields, "events": [{**event, "database": db}]}
    c.calls.append(replace(step, expect=replace(step.expect, fields=fields)))


def present(c, db, collection, exists):
    c.record("database_has_collection", "client.collection_exists",
             {"listCollections": 1, "filter": {"name": collection}},
             args={"database": db, "collection": collection}, exists=exists,
             errorCode=0, errorDomain=0, errorMessage="")
    route(c, db)


def acknowledge(c, rule, command, db=DATABASE, **extra):
    original = c.catalog.transition(command, db, c.collection, c.data, set())
    if rule == INDEX and "createIndexes" in command:
        extra["reply"] = Contains({**original.fields, "writeConcernError": failures.ERROR}, ("writeErrors",))
    c.calls[-1] = failures.inject(c.calls[-1], rule, original, success=False, error=failures.issue(), **extra)


def create(c, db, collection):
    c.record("database_create_collection", SETUP, {"create": collection},
             args={"database": db, "collection": collection}, name=collection)
    route(c, db)


def namespace(c, action, args):
    original = c.collection
    create(c, DATABASE, original)
    c.catalog.exists = True
    if action in ("createCollection", "rename"):
        target = original + "_dest"
        # Provision the private destination so the published setup drop has a definite effect.
        create(c, DATABASE, target)
        c.record("collection_drop_with_opts", SETUP, {"drop": target}, args={"collection": target})
        if action == "createCollection":
            require(args == {"collection": "coll_create"}, "auxiliary collection")
            command = {"create": target}
            c.collection = target
            c.catalog.exists = False
            c.record("database_create_collection", CATALOG, command)
            acknowledge(c, CATALOG, command)
        else:
            require(args == {"to": "coll_renamed"}, "rename into unused destination")
            command = {"renameCollection": DATABASE + "." + original, "to": DATABASE + "." + target}
            c.record("collection_rename_with_opts", CATALOG, command, args={"newName": target, "dropTarget": False})
            route(c, "admin")
            acknowledge(c, CATALOG, command, name=original)
        present(c, DATABASE, original, action == "createCollection")
        present(c, DATABASE, target, True)
    elif action == "dropCollection":
        require(args == {"collection": "coll"}, "drop the original collection")
        command = {"drop": original}
        c.record("collection_drop_with_opts", CATALOG, command)
        acknowledge(c, CATALOG, command)
        present(c, DATABASE, original, False)
    else:
        require(action == "dropDatabase" and args == {"database": "write-concern-errors-dropdb"},
                "drop only a disposable database")
        create(c, DISPOSABLE, original)
        command = {"dropDatabase": 1}
        c.record("database_drop_with_opts", CATALOG, command, args={"database": DISPOSABLE})
        route(c, DISPOSABLE)
        acknowledge(c, CATALOG, command, DISPOSABLE)
        present(c, DISPOSABLE, original, False)
        present(c, DATABASE, original, True)


def index(c, action, args):
    create(c, DATABASE, c.collection)
    c.catalog.exists = True
    if action == "createIndex":
        require(args == {"keys": {"x": 1}}, "automatic index name")
        command = {"createIndexes": c.collection, "indexes": [{"key": args["keys"], "name": "x_1"}]}
        c.record("collection_create_indexes_with_opts", INDEX, command, args={"models": [args]})
        acknowledge(c, INDEX, command)
    else:
        require((action, args) in (("dropIndex", {"name": "x_1"}), ("dropIndexes", {})),
                "named or wildcard index drop")
        keys = {"x": 1}
        setup = {"createIndexes": c.collection, "indexes": [{"key": keys, "name": "x_1"}]}
        reply = c.catalog.transition(setup, DATABASE, c.collection, c.data, set())
        c.record("collection_create_indexes_with_opts", SETUP, setup, reply=reply,
                 args={"models": [{"keys": keys, "options": {"name": "x_1"}}]})
        selector = args.get("name", "*")
        command = {"dropIndexes": c.collection, "index": selector}
        rule = WILDCARD if selector == "*" else INDEX
        c.record("collection_drop_index_with_opts", rule, command, args={"index": selector})
        acknowledge(c, rule, command)
    c.indexes()


def compile_program(row):
    require(set(row) == {"suite", "testIndex", "operation", "arguments", "command", "concern"}
            and row["suite"] in (COLLECTIONS, INDEXES) and row["concern"] == failures.ERROR
            and type(row["testIndex"]) is int, "catalog error inputs")
    c = CatalogClient("ack_catalog_" + row["suite"].split("-")[0] + "_" + str(row["testIndex"]))
    action = namespace if row["suite"] == COLLECTIONS else index
    action(c, row["operation"], row["arguments"])
    step, = (s for s in c.calls if failures.INJECT in s.rules)
    require(step.command == row["command"], "inject only on the declared operation")
    return c.finish()
