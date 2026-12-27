"""The libmongoc client bulk API has a distinct result and exception surface."""

from copy import deepcopy

from .atomic_client import AtomicClient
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
    options = ["hint", "collation"]
    if name in ("deleteOne", "deleteMany"):
        fields(args, ["namespace", "filter"], options)
        return {"delete": index, "filter": args["filter"], "multi": name == "deleteMany",
                **{k: args[k] for k in options if k in args}}
    require(name in ("updateOne", "updateMany", "replaceOne"), "unknown bulk method")
    change = "replacement" if name == "replaceOne" else "update"
    options.append("upsert")
    if name != "replaceOne":
        options.append("arrayFilters")
    if name != "updateMany":
        options.append("sort")
    fields(args, ["namespace", "filter", change], options)
    is_pipeline = type(args[change]) is list and name != "replaceOne"
    require(is_pipeline or type(args[change]) is dict and
            (name == "replaceOne") == (not any(k.startswith("$") for k in args[change])),
            "invalid update or replacement")
    op = {"update": index, "filter": args["filter"], "updateMods": args[change],
          "multi": name == "updateMany"}
    op.update({k: args[k] for k in options if k in args})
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


def execute(state, args, default_concern=None, catalogs=None):
    """Return one call obligation and the post-state keyed by full namespace."""
    optional = ("comment", "let", "bypassDocumentValidation")
    fields(args, ["models"], ["verboseResults", "ordered", "writeConcern", *optional])
    opts = {k: args[k] for k in optional if k in args}
    require(default_concern is None or default_concern == {"w": 1} and type(default_concern["w"]) is int,
            "modeled client concern")
    if "writeConcern" in args:
        require(args["writeConcern"] == {"w": "majority"}, "explicit majority only")
    ordered = args.get("ordered", True)
    verbose = args.get("verboseResults", False)
    require(type(ordered) is bool and type(verbose) is bool, "boolean bulk options")
    namespaces = {}
    ops = [translate(model, namespaces) for model in args["models"]]
    before = {i: state.get(ns, {}) for ns, i in namespaces.items()}
    validators = {i: catalogs[ns] for ns, i in namespaces.items() if catalogs and ns in catalogs}
    after, counts, outcomes = transition(before, len(namespaces), ops, ordered, set(), opts, validators)
    command = {"bulkWrite": 1, "ordered": ordered, "errorsOnly": not verbose,
               "ops": ops, "nsInfo": [{"ns": ns} for ns in namespaces], **opts}
    concern = args.get("writeConcern", default_concern)
    if concern:
        command["writeConcern"] = concern
    omitted = tuple(k for k in optional if k not in opts)
    event = {"name": "bulkWrite", "database": "admin", "command": Contains(command, omitted)}
    expected = {"events": [event], "success": not counts["nErrors"]}
    rules = ["client.monitor", "client.bulk_models", "client.bulk_options", "client.bulk_counts"]
    if any(op.get("upsert") and op.get("multi") for op in ops):
        rules.append("client.bulk_multi_upsert")
    if any(set(op).intersection(("arrayFilters", "collation", "sort", "hint")) for op in ops):
        rules.append("client.bulk_per_item")
    if opts:
        rules.append("client.bulk_command")
    if concern:
        rules.append("client.bulk_concern")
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


def option_histories():
    c = AtomicClient("bulk_check")
    c.insert([{"_id": 1, "name": "one"}])
    c.setup({"collMod": c.collection, "validator": {"name": {"$type": "string"}}})
    ns = "contract." + c.collection
    state = {ns: c.data}
    for key, options in ((2, {"bypassDocumentValidation": False}),
                         (2, {"bypassDocumentValidation": True}), (3, {})):
        args = {"models": [{"insertOne": {"namespace": ns, "document": {"_id": key, "name": key}}}],
                "verboseResults": True, **options}
        call, state = execute(state, args, catalogs={ns: c.catalog})
        c.calls.append(call)
    yield ClientHistory("driver-bulk-validation", (*c.calls, *readback(state)))

    c = Client("bulk_options")
    ns = "contract." + c.collection
    c.insert([{"_id": i, "values": [1, 2, i], "name": word}
              for i, word in enumerate(("café", "cafe", "tea", "TEA", "other"), 1)], many=True)
    single = {"namespace": ns, "hint": "_id_"}
    many = {"namespace": ns, "hint": {"_id": 1}}
    mode = {"locale": "fr", "strength": 1}
    models = [
        {"updateOne": {**single, "filter": {}, "sort": {"_id": 1}, "arrayFilters": [{"a": {"$gte": 2}}],
                       "update": {"$set": {"values.$[a]": 9}}}},
        {"updateMany": {**many, "filter": {"_id": {"$gt": 1}}, "arrayFilters": [{"n": {"$lte": 1}}],
                        "update": {"$set": {"values.$[n]": 5}}}},
        {"updateOne": {**single, "filter": {"name": "Café"}, "sort": {"_id": -1},
                       "collation": mode, "update": {"$set": {"picked": True}}}},
        {"updateMany": {**many, "filter": {"name": "CAFE"}, "collation": mode,
                        "update": {"$set": {"seen": True}}}},
        {"replaceOne": {**single, "filter": {}, "sort": {"_id": -1}, "collation": {"locale": "simple"},
                        "replacement": {"name": "end"}}},
        {"deleteOne": {**single, "filter": {"name": "END"}, "collation": mode}},
        {"deleteMany": {**many, "filter": {"name": "Tea"}, "collation": mode}},
    ]
    call, state = execute({ns: c.data}, {"models": models, "verboseResults": True,
                                         "comment": {"source": "options"}, "bypassDocumentValidation": False})
    yield ClientHistory("driver-bulk-choices", (*c.calls, call, *readback(state)))

    c = Client("bulk_let")
    ns = "contract." + c.collection
    c.insert([{"_id": i, "x": i} for i in (3, 2, 1)], many=True)
    call, state = execute({ns: c.data}, {
        "models": [{"updateOne": {"namespace": ns, "filter": {"$expr": {"$eq": ["$_id", "$$u"]}},
                                  "update": {"$inc": {"x": 8}}}},
                   {"deleteOne": {"namespace": ns, "filter": {"$expr": {"$eq": ["$_id", "$$d"]}}}}],
        "let": {"u": 1, "d": 2}, "verboseResults": True, "bypassDocumentValidation": True})
    yield ClientHistory("driver-bulk-variables", (*c.calls, call, *readback(state)))

    ns = "contract.bulk_concern"
    setup = Call(("client.concern_default",), None, {"api": "mongoc_client_set_write_concern", "w": 1},
                 Contains({"events": []}, ("error",)))
    getter = Call(("client.concern_default",), None, {"api": "mongoc_client_get_write_concern"},
                  Contains({"events": [], "w": 1}, ("error",)))
    calls = [setup, getter]
    state = {}
    for key in (1, 2, 3):
        args = {"models": [{"insertOne": {"namespace": ns, "document": {"_id": key}}}]}
        if key == 2:
            args["writeConcern"] = {"w": "majority"}
        call, state = execute(state, args, {"w": 1})
        calls.extend([call, getter])
    yield ClientHistory("driver-bulk-concern", (*calls, *readback(state)))
