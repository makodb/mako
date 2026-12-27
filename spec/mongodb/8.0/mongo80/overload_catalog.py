"""Database and catalog observations for the labelled overload suite."""

from dataclasses import replace

from .client import Call, event
from .terms import Bag, Contains, Elements, Kind, ok, require


LIST = "client.overload_catalog"
SESSION = "client.overload_sessions"
CASES = {"listDatabases": ("client", "find_databases_with_opts", "listDatabases"),
         "listDatabaseNames": ("client", "get_database_names_with_opts", "listDatabases"),
         "listCollections": ("database", "find_collections_with_opts", "listCollections"),
         "listCollectionNames": ("database", "get_collection_names_with_opts", "listCollections"),
         "listIndexes": ("collection", "find_indexes_with_opts", "listIndexes"),
         "listIndexNames": ("collection", "find_indexes_with_opts", "listIndexes"),
         "aggregate": ("database", "aggregate", "aggregate")}


def read(c, row):
    name, args = row["operation"], row["arguments"]
    scope, api, command = CASES[name]
    require(row["scope"] == scope, "catalog receiver")
    req = {"api": f"mongoc_{scope}_{api}", "collection": c.collection}
    result = {}
    if command == "aggregate":
        stages = [{"$listLocalSessions": {}}, {"$limit": 1}]
        require(args == {"pipeline": stages}, "local session read")
        req.update(pipeline=stages, opts={})
        cmd = {"aggregate": 1, "pipeline": stages, "cursor": {}}
        result["rows"] = [Contains({"_id": Contains({"id": Kind.UUID})})]
    elif command == "listIndexes":
        require(args == {}, "list all indexes")
        cmd = {command: c.collection, "cursor": {}}
        result["rows"] = [Contains({"name": "_id_", "key": {"_id": 1}})]
    else:
        require(args == ({} if name == "listDatabaseNames" else {"filter": {}}), "unfiltered list")
        req["opts"] = args
        cmd = {command: 1, **args}
        known = "contract" if scope == "client" else c.collection
        if name.endswith("Names"):
            cmd["nameOnly"] = True
            result["names"] = Elements(Kind.NONEMPTY, 1, some=known)
        else:
            result["rows"] = Elements(Contains({"name": Kind.NONEMPTY}), 1, some=Contains({"name": known}))
    item = event(cmd)
    if scope == "client":
        item["database"] = "admin"
    expect = Contains({"success": True, "events": [item], **result}, ("error",))
    rule = SESSION if command == "aggregate" else LIST
    c.calls.append(Call(("client.monitor", rule), command, req, expect))


def private_collections(plan):
    """Keep the no-filter list bounded even after earlier histories."""
    steps = []
    for step in plan.steps:
        request = {**step.request, "database": plan.name}
        result = step.expect.fields
        events = [{**item, "database": plan.name} for item in result["events"]]
        outcome = replace(step.expect, fields={**result, "events": events})
        steps.append(replace(step, request=request, expect=outcome))
    return replace(plan, steps=tuple(steps))


INDEX_WRITES = ("createIndex", "dropIndex", "dropIndexes")
BUILD = "client.overload_build"
REMOVE = "client.overload_remove"
VERIFY = "client.overload_indexes"


def build(c, args):
    # The published test explicitly requests 11, outside the two
    # directions shown in the manual. Do not rewrite its command.
    require(args == {"keys": {"x": 11}, "name": "x_11"} and type(args["keys"]["x"]) is int,
            "one published index specimen")
    model = {"keys": args["keys"], "options": {"name": args["name"]}}
    spec = {"key": args["keys"], "name": args["name"]}
    cmd = {"createIndexes": c.collection, "indexes": [spec]}
    c.call("create_indexes_with_opts", {"models": [model]}, (BUILD,), [cmd], reply=ok())


def write(c, row):
    name, args = row["operation"], row["arguments"]
    require(row["scope"] == "collection", "index writes require a collection")
    if name == "createIndex":
        build(c, args)
    else:
        require((name == "dropIndex" and args == {"name": "x_11"})
                or (name == "dropIndexes" and not args), "drop named secondary or wildcard")
        target = args.get("name", "*")
        cmd = {"dropIndexes": c.collection, "index": target}
        c.call("drop_index_with_opts", {"index": target}, (REMOVE,), [cmd])


def verify(c, row, success):
    secondary = ("setup" in row and not success) or (row["operation"] == "createIndex" and success)
    rows = [Contains({"name": "_id_", "key": {"_id": 1}})]
    if secondary:
        rows.append(Contains({"name": "x_11"}))
    cmd = {"listIndexes": c.collection, "cursor": {}}
    c.call("find_indexes_with_opts", {}, (VERIFY,), [cmd], rows=Bag(rows))
