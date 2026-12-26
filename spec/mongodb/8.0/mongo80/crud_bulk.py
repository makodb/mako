"""Distinguish ordinary collection bulk operations and client bulkWrite models."""

from copy import deepcopy
from dataclasses import replace

from . import bulk_client, collection_bulk, crud_writes
from .client import Client
from .crud_pairs import Pair
from .terms import require

BYPASS = crud_writes.BYPASS
OPTIONS = {"ordered": False, BYPASS: True, "let": {"n": 8}, "comment": {"kind": "bulk"}}
CLIENT = {**OPTIONS, "writeConcern": {"w": "majority"}, "verboseResults": True}
ITEM = {"collation", "hint", "sort", "upsert", "arrayFilters"}
APPEND = {"insertOne": "insert", "deleteOne": "remove_one", "deleteMany": "remove_many",
          "replaceOne": "replace_one", "updateOne": "update_one", "updateMany": "update_many"}
NAMESPACE = "contract.input"


def models(field):
    if field == "ordered":
        return [{"insertOne": {"document": {"_id": n}}} for n in (1, 3)]
    if field == "verboseResults":
        return [{"insertOne": {"document": {"_id": 3}}},
                {"updateOne": crud_writes.arguments("updateOne", "")},
                {"deleteOne": {"filter": {"_id": 1}}}]
    return [{"updateOne": crud_writes.arguments("updateOne", "")}]


def scoped(requests, ns):
    return [{method: {"namespace": ns, **args}} for model in requests for method, args in model.items()]


def collection(name, binding, args):
    opts = dict(args) if binding["operation"] == "bulkWrite" else {"requests": [{binding["operation"]: args}]}
    b = collection_bulk.CollectionBulk(name, ordered=opts.get("ordered", True))
    if "ordered" not in opts:
        i, = [i for i, s in enumerate(b.calls) if s.request["api"] == collection_bulk.CREATE]
        call = b.calls[i]
        request = deepcopy(call.request)
        del request["opts"]["ordered"]
        b.calls[i] = replace(call, request=request)
    b.configure(comment=opts.get("comment"), variables=opts.get("let"), bypass=opts.get(BYPASS))
    source = Client(b.name)
    source.insert(crud_writes.ROWS, many=True)
    b.calls.extend(source.calls)
    b.data = source.data
    for model in opts["requests"]:
        method, = model
        entry = dict(model[method])
        selector = entry.pop("filter", None)
        document = next((entry.pop(k) for k in ("document", "replacement", "update") if k in entry), None)
        require(entry.keys() <= ITEM, "ordinary bulk operation options")
        b.append(APPEND[method], selector, document, opts=entry)
    index = len(b.calls)
    plan = b.submit()
    return replace(plan, name="driver-" + name), index


def client(name, binding, args):
    c = Client(name)
    c.insert(crud_writes.ROWS, many=True)
    ns = "contract." + c.collection
    if binding["operation"] == "bulkWrite":
        opts = deepcopy(args)
        for request in opts["models"]:
            fields, = request.values()
            require(fields["namespace"] == NAMESPACE, "one initial client namespace")
            fields["namespace"] = ns
    else:
        opts = {"models": scoped([{binding["operation"]: args}], ns)}
    call, state = bulk_client.execute({ns: c.data}, opts)
    event, = call.expect.fields["events"]
    cmd = event["command"]
    if "writeConcern" not in opts:
        event = {**event, "command": replace(cmd, absent=(*cmd.absent, "writeConcern"))}
        call = replace(call, expect=replace(call.expect, fields={**call.expect.fields, "events": [event]}))
    index = len(c.calls)
    c.calls.append(call)
    c.calls.extend(bulk_client.readback(state))
    return c.finish(), index


def pairs():
    for owner, samples, compile_call in (("Collection", OPTIONS, collection), ("MongoClient", CLIENT, client)):
        rule = "client.crud_" + ("collection_bulk" if owner == "Collection" else "client_bulk")
        for field, value in samples.items():
            entries = models(field)
            args = {"requests": entries} if owner == "Collection" else {"models": scoped(entries, NAMESPACE)}
            yield Pair(owner + ".bulkWrite", field, value, args, compile_call, rule)
        for method in APPEND:
            for field, value in crud_writes.SAMPLES[method].items():
                if field in ITEM:
                    args = crud_writes.arguments(method, field)
                    yield Pair(owner + ".WriteModel." + method, field, value, args, compile_call, rule + "_item")


def wire():
    """A missing binding yields an item error in both write command families."""
    from .bulk import Bulk
    from .model import Model
    for many in (True, False):
        for present in (True, False):
            marker = str(int(many)) + "_" + str(int(present))
            opts = {"arrayFilters": [{"i": 1}]} if present else {}
            selector = {} if many else {"_id": 2}
            m = Model("array_filter_" + marker, "docs", "array_filter_" + marker)
            m.issue({"insert": m.collection, "documents": crud_writes.ROWS})
            change = {"q": selector, "u": crud_writes.FILTERED, "multi": many, **opts}
            m.issue({"update": m.collection, "updates": [change]})
            m.issue({"find": m.collection, "sort": crud_writes.ORDER})
            yield m.finish()

            b = Bulk("bulk_filter_" + marker, ("docs",))
            b.issue([{"insert": 0, "document": row} for row in crud_writes.ROWS])
            b.issue([{"update": 0, "filter": selector, "updateMods": crud_writes.FILTERED,
                      "multi": many, **opts}], errors_only=False)
            yield b.finish()
