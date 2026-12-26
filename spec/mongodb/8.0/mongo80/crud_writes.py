"""Set and omit controls for collection writes and the three atomic operations."""

from dataclasses import replace

from . import writes
from .atomic_client import AtomicClient
from .client import ComparedCall
from .crud_pairs import Pair
from .terms import Contains, Kind, Step, fail, require

ORDER = {"_id": 1}
ROWS = [{"_id": 1, "v": 1, "a": [1, 2]}, {"_id": 2, "v": 2, "a": [2, 1]}]
COMMENT = {"kind": "write"}
BYPASS = "bypassDocumentValidation"
INSERT = {BYPASS: True, "comment": COMMENT}
DELETE = {"collation": {"locale": "simple"}, "hint": "_id_", "let": {"n": 7}, "comment": COMMENT}
REPLACE = {**DELETE, BYPASS: True, "upsert": True}
UPDATE = {**REPLACE, "arrayFilters": [{"i": 1}]}
ATOMIC = {"sort": {"_id": -1}, "projection": {"v": 1}, "maxTimeMS": 60000}
IMAGE = {**ATOMIC, "returnDocument": "AFTER"}
SAMPLES = {
    "insertOne": INSERT,
    "insertMany": {**INSERT, "ordered": False},
    "deleteOne": DELETE,
    "deleteMany": DELETE,
    "replaceOne": {**REPLACE, "sort": {"_id": -1}},
    "updateOne": {**UPDATE, "sort": {"_id": -1}},
    "updateMany": UPDATE,
    "findOneAndDelete": {**DELETE, **ATOMIC},
    "findOneAndReplace": {**REPLACE, **IMAGE},
    "findOneAndUpdate": {**UPDATE, **IMAGE},
}
FILTERED = {"$set": {"a.$[i]": 9}}
FAIL_SORT = "client.crud_many_sort"


def arguments(method, key):
    if method == "insertOne":
        return {"document": {"_id": 3, "v": 3}}
    if method == "insertMany":
        docs = [{"_id": 3}, {"_id": 4}]
        if key == "ordered":
            docs.insert(0, {"_id": 1})
        return {"documents": docs}
    selector = {} if method.endswith("Many") else {"_id": 2}
    if key == "upsert":
        selector = {"_id": 7}
    base = {"filter": selector}
    if method in ("findOneAndReplace", "replaceOne"):
        base["replacement"] = {"v": 6}
    elif "update" in method.lower():
        base["update"] = FILTERED if key == "arrayFilters" else {"$inc": {"v": 5}}
    return base


def invalid(c, method, args, code):
    """Separate missing array bindings from a rejected multi-update command."""
    error = Contains({"domain": "server", "code": code, "message": Kind.NONEMPTY})
    request = {"filter": args["filter"], "update": args["update"]}
    if method == "findOneAndUpdate":
        command = {"findAndModify": c.collection, "query": args["filter"], "update": args["update"]}
        c.call("find_and_modify_with_opts", request, (), [command], success=False,
               absent=("arrayFilters",), error=error, reply=fail(code))
        return
    item = {"q": args["filter"], "u": args["update"]}
    if method == "updateMany":
        item["multi"] = True
    if "sort" in args:
        request["opts"] = {"sort": args["sort"]}
        item["sort"] = args["sort"]
    cmd = {"update": c.collection, "updates": [Contains(item, ("arrayFilters",))]}
    counts = {"matchedCount": 0, "modifiedCount": 0, "upsertedCount": 0}
    if "sort" in args:
        reply = Contains({**counts, "errorReplies": [fail(code)]}, ("upsertedId", "writeErrors", "writeConcernErrors"))
    else:
        reply = Contains({**counts, "writeErrors": [writes.write_error(0, code)]},
                         ("upsertedId", "errorReplies", "writeConcernErrors"))
    api = "update_many" if method == "updateMany" else "update_one"
    c.call(api, request, (), [cmd], success=False, absent=("sort", "arrayFilters"), error=error, reply=reply)


def check_options(call, method, args):
    """Keep collection options at command level and update/delete options in statements."""
    entry, = call.expect.fields["events"]
    command = entry["command"]
    body = dict(command.fields)
    request = dict(call.request)
    supported = set(SAMPLES[method])
    if method == "updateMany":
        supported.add("sort")
    if method.startswith("findOneAnd"):
        for option, wire in (("returnDocument", "new"), ("projection", "fields")):
            if option in supported:
                supported.remove(option)
                supported.add(wire)
    if call.command in ("update", "delete"):
        path = call.command + "s"
        statement, = body[path]
        nested = supported & {"collation", "upsert", "hint", "sort", "arrayFilters"}
        fields = dict(statement.fields)
        if "upsert" not in args:
            fields.pop("upsert", None)
        absent = (supported | {"comment", BYPASS, "let"}) - fields.keys()
        body[path] = [replace(statement, fields=fields, absent=tuple(sorted(absent)))]
        require(nested.isdisjoint(body), "statement options at operation scope")
    add = {k: args[k] for k in (BYPASS, "maxTimeMS", "comment") if k in args}
    if add:
        request["opts"] = {**request.get("opts", {}), **add}
        body.update(add)
    omitted = tuple(sorted((set(command.absent) | supported) - body.keys()))
    fields = {**call.expect.fields, "events": [{**entry, "command": Contains(body, omitted)}]}
    return replace(call, request=request, expect=replace(call.expect, fields=fields))


def compile_call(name, binding, args):
    method = binding["operation"]
    c = AtomicClient(name)
    c.insert(ROWS, many=True)
    if args.get("update") == FILTERED and "arrayFilters" not in args:
        invalid(c, method, args, 2)
    elif method == "updateMany" and "sort" in args:
        invalid(c, method, args, 9)
    elif method.startswith("findOneAnd"):
        options = {k: v for k, v in args.items() if k not in ("maxTimeMS", BYPASS)}
        if "returnDocument" in options:
            require(options["returnDocument"] == "AFTER", "updated image only")
            options["returnDocument"] = "After"
        c.modify(method, options, bypass=args.get(BYPASS, False))
    elif method.startswith("insert"):
        many = method == "insertMany"
        c.insert(args["documents"] if many else [args["document"]], many=many, ordered=args.get("ordered"))
    elif method.startswith("delete"):
        c.delete(args["filter"], many=method == "deleteMany", compare=args.get("collation"), hint=args.get("hint"),
                 let=args.get("let"))
    else:
        changed = args["replacement"] if method == "replaceOne" else args["update"]
        c.update(args["filter"], changed, replace=method == "replaceOne", many=method == "updateMany",
                 upsert=args.get("upsert", False), sort=args.get("sort"), let=args.get("let"), hint=args.get("hint"),
                 compare=args.get("collation"), array_filters=args.get("arrayFilters"))
    index = len(c.calls) - 1
    c.calls[index] = check_options(c.calls[index], method, args)
    if method == "updateMany" and "sort" in args:
        call = c.calls[index]
        item = Contains({"matchedCount": 0, "modifiedCount": 0, "writeErrors": [writes.write_error(0, 9)]})
        other = replace(call.expect, fields={**call.expect.fields, "reply": item})
        c.calls[index] = ComparedCall.alongside(call, "client.crud_sort_item", other)
    c.find({}, sort=ORDER)
    return c.finish(), index


def pairs():
    for method, options in SAMPLES.items():
        for key, value in options.items():
            command = "atomic" if method.startswith("findOneAnd") else method.removesuffix("One").removesuffix("Many")
            rule = "client.crud_" + command
            if key == "arrayFilters":
                rule = "client.crud_filters"
            yield Pair("Collection." + method, key, value, arguments(method, key), compile_call, rule)
    yield Pair("Collection.updateMany", "sort", {"_id": -1}, arguments("updateMany", "sort"), compile_call,
               FAIL_SORT, rejected=True)


def wire_sort():
    """The release test selects a command error, with a successful neighboring update."""
    from .model import Model
    for multi in (False, True):
        for sorted_write in (False, True):
            name = f"sort_update_{int(multi)}_{int(sorted_write)}"
            m = Model(name, name)
            m.issue({"insert": name, "documents": ROWS})
            item = {"q": {} if multi else {"_id": 2}, "u": {"$inc": {"v": 5}}, "multi": multi}
            if sorted_write:
                item["sort"] = {"_id": -1}
            command = {"update": name, "updates": [item]}
            if multi and sorted_write:
                reject = Contains(fail(9).fields, ("writeErrors", "writeConcernError"))
                m.steps.append(Step(("wire.frame", "wire.body", "update.sort_multi"),
                                    {**command, "$db": m.database}, reject))
            else:
                m.issue(command)
            m.issue({"find": name, "sort": ORDER})
            yield m.finish()
