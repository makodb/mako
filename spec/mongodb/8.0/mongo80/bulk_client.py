"""The libmongoc client bulk API has a distinct result and exception surface."""

from copy import deepcopy

from .bulk import transition
from .client import Call, Client, ClientHistory
from .query import fields
from .terms import Contains, Kind, Long, require


def translate(model, namespaces):
    require(type(model) is dict and len(model) == 1, "one method per write model")
    name, args = next(iter(model.items()))
    ns = args["namespace"]
    require(type(ns) is str and "." in ns, "fully qualified namespace")
    index = namespaces.setdefault(ns, len(namespaces))
    if name == "insertOne":
        fields(args, ["namespace", "document"])
        return {"insert": index, "document": args["document"]}
    if name in ("deleteOne", "deleteMany"):
        fields(args, ["namespace", "filter"])
        return {"delete": index, "filter": args["filter"], "multi": name == "deleteMany"}
    require(name in ("updateOne", "updateMany", "replaceOne"), "unknown bulk method")
    change = "replacement" if name == "replaceOne" else "update"
    fields(args, ["namespace", "filter", change], ["upsert"])
    is_pipeline = type(args[change]) is list and name != "replaceOne"
    require(is_pipeline or type(args[change]) is dict and
            (name == "replaceOne") == (not any(k.startswith("$") for k in args[change])),
            "invalid update or replacement")
    op = {"update": index, "filter": args["filter"], "updateMods": args[change],
          "multi": name == "updateMany"}
    if "upsert" in args:
        op["upsert"] = args["upsert"]
    return op


def verbose_item(result, index, op, item):
    if "insert" in op:
        result["insertResults"][index] = {"insertedId": op["document"]["_id"]}
    elif "delete" in op:
        result["deleteResults"][index] = {"deletedCount": Long(item["n"])}
    else:
        entry = {"matchedCount": Long(item["n"]), "modifiedCount": Long(item["nModified"])}
        if "upserted" in item:
            entry["upsertedId"] = item["upserted"]["_id"]
        result["updateResults"][index] = entry


def execute(state, args):
    """Return one call obligation and the post-state keyed by full namespace."""
    fields(args, ["models"], ["verboseResults", "ordered"])
    ordered = args.get("ordered", True)
    verbose = args.get("verboseResults", False)
    require(type(ordered) is bool and type(verbose) is bool, "boolean bulk options")
    namespaces = {}
    ops = [translate(model, namespaces) for model in args["models"]]
    before = {i: state.get(ns, {}) for ns, i in namespaces.items()}
    after, counts, outcomes = transition(before, len(namespaces), ops, ordered, set())
    command = {"bulkWrite": 1, "ordered": ordered, "errorsOnly": not verbose,
               "ops": ops, "nsInfo": [{"ns": ns} for ns in namespaces]}
    event = {"name": "bulkWrite", "database": "admin", "command": Contains(command)}
    expected = {"events": [event], "success": not counts["nErrors"]}
    rules = ["client.monitor", "client.bulk_models", "client.bulk_options", "client.bulk_counts"]
    if any(type(op.get("updateMods")) is list for op in ops):
        rules.append("client.bulk_pipeline")
    absent = []
    if len(outcomes) > counts["nErrors"]:
        result = {key + "Count": Long(counts["n" + key.title()])
                  for key in ("inserted", "matched", "modified", "upserted", "deleted")}
        if verbose:
            rules.append("client.bulk_verbose")
            result.update(insertResults={}, updateResults={}, deleteResults={})
            for outcome in outcomes:
                item = outcome.fields
                if "code" not in item:
                    i = item["idx"]
                    verbose_item(result, str(i), ops[i], item)
        expected["result"] = result
    else:
        absent.append("result")
    if counts["nErrors"]:
        rules.append("client.bulk_exception")
        errors = {str(item["idx"]): {"code": item["code"], "message": Kind.NONEMPTY,
                                     "details": Kind.DOCUMENT}
                  for item in (out.fields for out in outcomes) if "code" in item}
        expected["exception"] = {"writeErrors": errors, "writeConcernErrors": {}, "topLevelError": False}
    else:
        absent.append("exception")
    request = {"api": "mongoc_bulkwrite_execute", **deepcopy(args)}
    step = Call(tuple(rules), "bulkWrite", request, Contains(expected, tuple(absent)))
    return step, {**state, **{ns: after[i] for ns, i in namespaces.items()}}


def histories():
    for verbose in (None, False, True):
        a, b = [f"contract.bulk_{verbose}_{suffix}" for suffix in ("a", "b")]
        args = {"models": [
            {"insertOne": {"namespace": a, "document": {"_id": 1, "v": 2}}},
            {"insertOne": {"namespace": b, "document": {"_id": 1, "v": 4}}},
            {"insertOne": {"namespace": a, "document": {"_id": 2, "v": 1}}},
            {"updateMany": {"namespace": a, "filter": {}, "update": {"$inc": {"v": 1}}}},
            {"updateOne": {"namespace": b, "filter": {"_id": 5}, "upsert": True,
                           "update": {"$set": {"v": 2}}}},
            {"replaceOne": {"namespace": b, "filter": {"_id": 7}, "upsert": True,
                            "replacement": {"v": 3}}},
            {"deleteOne": {"namespace": b, "filter": {"_id": 1}}},
            {"deleteMany": {"namespace": a, "filter": {"v": {"$gt": 2}}}},
            {"updateOne": {"namespace": b, "filter": {"_id": 5}, "update": [{"$set": {"f": 1}}]}},
            {"updateMany": {"namespace": b, "filter": {}, "update": [{"$addFields": {"g": 2}}]}},
        ]}
        if verbose is not None:
            args["verboseResults"] = verbose
        call, state = execute({}, args)
        yield ClientHistory(f"driver-bulk-{verbose}", (call, *readback(state)))

    for ordered in (True, False):
        for verbose in (True, False):
            for position, keys in enumerate(((1, 2), (2, 1), (1, 1))):
                name = f"bulk_{int(ordered)}_{int(verbose)}_{position}"
                seed = Client(name)
                seed.insert([{"_id": 1}])
                ns = "contract." + seed.collection
                args = {"ordered": ordered, "verboseResults": verbose, "models": [
                    {"insertOne": {"namespace": ns, "document": {"_id": key}}} for key in keys]}
                call, state = execute({ns: seed.data}, args)
                yield ClientHistory("driver-" + name, (*seed.calls, call, *readback(state)))


def readback(state):
    for ns, data in state.items():
        database, collection = ns.split(".", 1)
        require(database == "contract", "client readback database")
        reader = Client("readback")
        reader.collection, reader.data = collection, data
        reader.find({}, sort={"_id": 1})
        yield from reader.calls
