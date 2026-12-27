"""Independent writer and reader clients for the three watch scopes."""

from dataclasses import replace

from . import streams, watch_failures, watch_programs
from .client import Call, event
from .terms import Bag, Bind, Contains, Elements, Kind, Ref, require


INDEX = {watch_programs.BASE: tuple(range(13, 19)), watch_failures.ERRORS: (2,)}
ACTOR = "client.watch_writer"
SCOPE = "client.watch_scope"
GLOBAL = {"globalCollection0": (0, 0), "globalDb1Collection0": (1, 0), "globalDb0Collection1": (0, 1)}
SCOPES = {"collection0": "collection", "database0": "database", "client0": "client"}
FILTER = [{"$match": {"fullDocument.z": 3}}]
EXCLUDE_CREATE = [{"$match": {"operationType": {"$ne": "create"}}}]
EXPANSION = "client.watch_expansion"


def address(c, target):
    db, collection = GLOBAL[target]
    return {"db": "contract" + ("_other" if db else ""), "coll": c.collection + ("_other" if collection else "")}


def writer(c):
    c.calls.append(Call((ACTOR,), None, {"api": "mongoc_client_new", "clientSlot": 1},
                        Contains({"success": True, "events": []}, ("error",))))


def opening(c, pipeline, scope, *, expanded=None, check_omission=False):
    require(pipeline in ([], FILTER, watch_failures.REMOVE, EXCLUDE_CREATE), "reviewed change-stream stages")
    require(expanded is None or expanded is True, "omitted or enabled expansion")
    index = len(c.calls)
    c.offsets.append(index)
    c.watch(pipeline, scope=scope)
    call = c.calls[index]
    started, = call.expect.fields["events"]
    body = started["command"]
    fields = {**body.fields, "cursor": {}}
    opts = dict(call.request["opts"])
    del opts["batchSize"]
    if expanded:
        opts["showExpandedEvents"] = True
        stage, *rest = fields["pipeline"]
        fields["pipeline"] = [{"$changeStream": {**stage["$changeStream"], "showExpandedEvents": True}}, *rest]
    if expanded or check_omission:
        call = replace(call, rules=(*call.rules, EXPANSION))
    event0 = {**started, "command": replace(body, fields=fields)}
    outcome = replace(call.expect, fields={**call.expect.fields, "events": [event0]})
    c.calls[index] = replace(call, request={**call.request, "opts": opts}, expect=outcome)
    c.batch_size = 0  # No explicit limit on getMore either.


def insert(c, actor, args, index):
    require(actor in GLOBAL, "identified writer")
    return generated(c, address(c, actor), args, index, external=True)


def generated(c, ns, args, index, *, external):
    require(set(args) == {"document"} and "_id" not in args["document"], "generated event id")
    oid = Ref("changeId" + str(index), Kind.OBJECT_ID)
    sent = {"_id": Bind(oid.name, oid.kind, fresh=True), **args["document"]}
    cmd = event({"insert": ns["coll"], "documents": [sent]})
    request = {"api": "mongoc_collection_insert_one",
               "database": ns["db"], "collection": ns["coll"], **args}
    if external:
        request["clientSlot"] = 1
    result = Contains({"events": [{**cmd, "database": ns["db"]}], "success": True,
                       "reply": Contains({"insertedCount": 1, "insertedId": oid})}, ("error",))
    c.offsets.append(len(c.calls))
    rules = (ACTOR if external else "client.insert", "client.monitor", "client.oid")
    c.calls.append(Call(rules, "insert", request, result))
    return {"_id": oid, **args["document"]}


def iterate(c, ns, doc, first):
    c.offsets.append(len(c.calls))
    change = streams.Change("insert", doc["_id"], None, doc)
    expected = streams.event(change, ns, Kind.TOKEN, Kind.LOGICAL_TIME)
    expected = replace(expected, fields={**expected.fields, "ns": ns})
    c.stream("change_stream_next", SCOPE, request={"iterateWatch": True}, event=expected,
             continuations=Elements(c.continuation(c.cursor), minimum=int(first)))
    c.status()


def readback(c, docs):
    plan = c.finish()
    steps = list(plan.steps[:-1])
    for actor, rows in sorted(docs.items()):
        ns = address(c, actor)
        find = event({"find": ns["coll"], "filter": {}})
        request = {"api": "mongoc_collection_find_with_opts", "database": ns["db"],
                   "collection": ns["coll"], "filter": {}}
        result = Contains({"success": True, "events": [{**find, "database": ns["db"]}],
                           "rows": Bag(rows)}, ("error",))
        steps.append(Call(("client.find", "client.monitor", "client.oid"), "find", request, result))
    return replace(plan, steps=tuple(steps)), c.offsets


def compile_program(row):
    require(set(row) == {"suite", "testIndex", "steps"} and type(row["testIndex"]) is int
            and row["testIndex"] in INDEX.get(row["suite"], ()), "published watch with separate writer")
    return scoped(row)


def scoped(row):
    head, *tail = row["steps"]
    require(all(set(s) == {"name", "actor", "arguments"} for s in row["steps"])
            and head["name"] == "createChangeStream" and head["actor"] in SCOPES
            and set(head["arguments"]) == {"pipeline"}, "watch on one declared scope")
    c = watch_programs.Program(row)
    writer(c)
    scope = SCOPES[head["actor"]]
    pipeline = head["arguments"]["pipeline"]
    opening(c, pipeline, scope)
    documents = {}
    queue = []
    reads = 0
    for i, op in enumerate(tail):
        actor = op["actor"]
        if op["name"] == "insertOne":
            require(not reads, "writes before iteration")
            doc = insert(c, actor, op["arguments"], i)
            documents.setdefault(actor, []).append(doc)
            db, coll = GLOBAL[actor]
            visible = scope == "client" or (db == 0 and (scope == "database" or coll == 0))
            if visible and (pipeline != FILTER or doc.get("z") == 3):
                queue.append((address(c, actor), doc))
        else:
            require(op == {"name": "iterateUntilDocumentOrError", "actor": "changeStream0", "arguments": {}}
                    and queue, "a visible change is waiting")
            ns, doc = queue.pop(0)
            if pipeline == watch_failures.REMOVE:
                require(not reads and not queue, "single fatal change")
                watch_failures.fatal(c)
            else:
                iterate(c, ns, doc, not reads)
            reads += 1
    require(reads and not queue, "consume every visible change")
    return readback(c, documents)
