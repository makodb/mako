"""Executable C histories for the original source-only CRUD audits."""

from copy import deepcopy
from dataclasses import replace

from . import bulk_client, output_client
from .atomic_client import AtomicClient
from .client import Call, ClientHistory, example_call
from .terms import Contains, Number, ok, require


def namespace(entry):
    return entry["databaseName"] + "." + entry["collectionName"]


def seed(c, docs):
    if docs:
        c.insert(docs, many=True)
    else:
        create = {"create": c.collection}
        c.call("write_command_with_opts", {"command": create}, ("client.write_command",), [create], reply=ok())
    c.catalog.exists = True


def located(call, db):
    if db == "contract":
        return call
    # Keep each input database distinct, including on the readback.
    fields = call.expect.fields
    events = [{**e, "database": db} for e in fields["events"]]
    return replace(call, request={**call.request, "database": db},
                   expect=replace(call.expect, fields={**fields, "events": events}))


def sorted_reply(step):
    """Independent command-level counts requested by the sorted write suites."""
    response = step.expect.fields
    require(response["success"] and len(response["events"]) == 1, "one successful command")
    if step.command == "bulkWrite":
        counts = response["result"]
        summary = {"ok": Number(1), "nErrors": Number(0, True),
                   "nMatched": Number(int(counts["matchedCount"]), True),
                   "nModified": Number(int(counts["modifiedCount"]), True)}
    else:
        counts = response["reply"].fields
        require(step.command == "update" and not counts["upsertedCount"], "sorted existing document")
        summary = {"ok": Number(1), "n": Number(counts["matchedCount"], True)}
    fields = {**response, "succeeded": [{"name": step.command, "reply": Contains(summary)}]}
    return replace(step, rules=(*step.rules, "client.sorted_reply"),
                   request={**step.request, "observeWriteResult": True}, expect=replace(step.expect, fields=fields))


def bulk(name, vector, args):
    calls, sources, names, dbs = [], {}, {}, {}
    for i, entry in enumerate(vector["initial"]):
        original = namespace(entry)
        require(original not in names, "unique initial namespace")
        db = dbs.setdefault(entry["databaseName"], "contract" if not dbs else "contract_" + str(len(dbs)))
        c = AtomicClient(name + "_" + str(i))
        seed(c, entry["documents"])
        calls.extend(located(step, db) for step in c.calls)
        key = db + "." + c.collection
        names[original] = key
        sources[key] = c.data
    for model in args["models"]:
        [operation] = model.values()
        require(operation["namespace"] in names, "known bulk namespace")
        operation["namespace"] = names[operation["namespace"]]
    default = vector["default"]
    if default is not None:
        require(default == {"w": 1} and type(default["w"]) is int, "explicit w one")
        calls.append(Call(("client.concern_default",), None,
                          {"api": "mongoc_client_set_write_concern", "w": 1}, Contains({"events": []}, ("error",))))
    step, after = bulk_client.execute(sources, args, default)
    if any("sort" in next(iter(model.values())) for model in args["models"]):
        step = sorted_reply(step)
    calls.append(step)
    for key, data in after.items():
        db, collection = key.split(".", 1)
        c = AtomicClient("reader")
        c.collection, c.data = collection, data
        c.find({}, sort={"_id": 1})
        calls.append(located(c.calls[-1], db))
    return ClientHistory("driver-" + name, tuple(calls), vector["profile"])


def setup(c, operation, args, target):
    if operation == "createIndex":
        require(args == {"keys": {"x": 1}, "unique": True}, "one reviewed unique key")
        c.setup({"createIndexes": c.collection, "indexes": [{"key": args["keys"], "name": "x_1", "unique": True}]})
    else:
        require(operation == "modifyCollection" and args["collection"] == target and len(args) == 2,
                "reviewed collection modification")
        c.setup({"collMod": c.collection, "validator": args["validator"]})


def published(vector):
    require(set(vector) == {"suite", "testIndex", "profile", "initial", "steps", "default", "level"},
            "source inputs only")
    require(vector["steps"] and all(set(s) == {"name", "arguments"} for s in vector["steps"]),
            "operation inputs only")
    require(vector["profile"] in ("standalone", "replica") and type(vector["testIndex"]) is int
            and vector["testIndex"] >= 0 and vector["suite"]
            and all(char.isascii() and (char.isalnum() or char in "-_") for char in vector["suite"]),
            "private CRUD program")
    name = "crud_" + vector["suite"] + "_" + str(vector["testIndex"])
    *before, last = vector["steps"]
    operation, args = last["name"], deepcopy(last["arguments"])
    if operation == "clientBulkWrite":
        require(not before and not vector["level"], "one bulk call")
        return bulk(name, vector, args)
    require(vector["default"] is None, "collection default")
    c = AtomicClient(name)
    dest = AtomicClient(name + "_out")
    if vector["initial"]:
        initial, *extra = vector["initial"]
        seed(c, initial["documents"])
        if extra:
            require(len(extra) == 1 and not extra[0]["documents"] and operation == "aggregate",
                    "one initially empty secondary collection")
            seed(dest, [])
            c.calls.extend(dest.calls)
            dest.calls.clear()
    else:
        require(vector["suite"] == "find-allowdiskuse", "missing initial data")
    for step in before:
        setup(c, step["name"], step["arguments"], vector["initial"][0]["collectionName"])
    final_stage = args["pipeline"][-1] if operation == "aggregate" and args.get("pipeline") else {}
    if set(final_stage).intersection(("$out", "$merge")):
        if "$merge" in final_stage:
            require(set(final_stage["$merge"]) == {"into"}, "default merge into a private collection")
            final_stage["$merge"]["into"] = dest.collection
        else:
            final_stage["$out"] = dest.collection
        output_client.execute(c, dest, args.pop("pipeline"), inherited=vector["level"], **args)
        dest.find({}, sort={"_id": 1})
        c.calls.extend(dest.calls)
    else:
        require(vector["level"] is None, "inherited output concerns only")
        if operation.startswith("findOneAnd"):
            c.modify(operation, args)
        else:
            example_call(c, operation, args)
            if "sort" in args:
                c.calls[-1] = sorted_reply(c.calls[-1])
    if vector["initial"]:
        c.find({}, sort={"_id": 1})
    return replace(c.finish(), profile=vector["profile"])


def histories(items):
    for item in items:
        yield published(item)
