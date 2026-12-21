"""Successful writes followed by a published acknowledgement error at the C API."""

from copy import deepcopy
from dataclasses import replace

from .atomic_client import AtomicClient
from .client import Call, Client, event
from .collection_bulk import CollectionBulk
from .terms import Bind, Contains, Kind, Long, Number, Ref, TextIncludes, ok, require


PREFIX = "read_write_concern/write-concern-errors/"
DATABASE = "write-concern-errors-tests"
SUITES = ("crud", "findAndModify", "aggregate", "bulkWrite", "client-bulkWrite")
ERROR = {"code": 79, "codeName": "UnknownReplWriteConcern", "errmsg": "Triggered by failpoint"}
INJECT = "client.concern_inject"
ORDINARY = "client.concern_crud"
ATOMIC = "client.concern_atomic"
OUTPUT = "client.concern_output"
BATCH = "client.concern_batch"
BULK = "client.concern_bulk"
RULES = frozenset((INJECT, ORDINARY, ATOMIC, OUTPUT, BATCH, BULK))


def issue():
    return Contains({"code": ERROR["code"], "writeConcern": True, "message": TextIncludes((ERROR["errmsg"],))})


def inject(step, rule, original, **fields):
    events = step.expect.fields["events"]
    require(len(events) == 1 and events[0]["name"] == step.command, "one acknowledged write")
    request = {**step.request, "injectConcern": dict(ERROR)}
    outcome = Contains({"events": events, "beforeConcern": original, **fields})
    return replace(step, request=request, expect=outcome, rules=("client.monitor", INJECT, rule))


def write_document(doc, i):
    require(set(doc) == {"x"} and type(doc["x"]) is int, "insert without a supplied id")
    return {"_id": Bind("insert" + str(i), Kind.OBJECT_ID, fresh=True), **doc}


def readback(c, docs):
    reader = Client(c.name)
    reader.find({}, sort={"x": 1, "_id": 1})
    step, = reader.calls
    rows = [{"_id": Ref("insert" + str(i)), **doc} for i, doc in enumerate(docs)]
    rows.sort(key=lambda row: row["x"])
    c.calls.append(replace(step, expect=replace(step.expect, fields={**step.expect.fields, "rows": rows})))


def writes(c, name, args):
    docs = []
    if name in ("insertOne", "insertMany"):
        many = name == "insertMany"
        docs = args["documents"] if many else [args["document"]]
        require(set(args) == ({"documents"} if many else {"document"}) and len(docs) == (2 if many else 1),
                "published inserts")
        command = {"insert": c.collection, "ordered": True,
                   "documents": [write_document(doc, i) for i, doc in enumerate(docs)]}
        reply = {"insertedCount": len(docs)}
        if not many:
            reply["insertedId"] = Ref("insert0")
        c.call("insert_many" if many else "insert_one", args, (ORDINARY,), [command], reply=Contains(reply))
    elif name in ("updateOne", "updateMany", "replaceOne"):
        field = "replacement" if name == "replaceOne" else "update"
        require(set(args) == {"filter", field}, "update operands")
        c.update(args["filter"], args[field], many=name == "updateMany", replace=field == "replacement")
    else:
        require(name in ("deleteOne", "deleteMany") and set(args) == {"filter"}, "delete operands")
        c.delete(args["filter"], many=name == "deleteMany")
    step = c.calls.pop()
    original = {"n": Number(len(docs), True)}
    if step.command == "update":
        original["nModified"] = Number(0, True)
    reply = step.expect.fields["reply"]
    reply = replace(reply, fields={**reply.fields, "writeConcernErrors": [ERROR]}, absent=(*reply.absent, "writeErrors"))
    c.calls.append(inject(step, ORDINARY, ok(**original), success=False, error=issue(), reply=reply))
    readback(c, docs)


def modify(c, name, args):
    step = c.modify(name, args)
    original = step.expect.fields["reply"]
    require(original.fields["value"] is None, "no matching record")
    reply = Contains({**original.fields, "writeConcernError": ERROR}, ("writeErrors",))
    c.calls[-1] = inject(step, ATOMIC, original, success=False, error=issue(), reply=reply)
    c.find({}, sort={"_id": 1})


def aggregate(c, name, args):
    require(name == "aggregate" and set(args) == {"pipeline"}, "writing pipeline")
    stages = args["pipeline"]
    first, terminal = stages
    require(first == {"$match": {"_id": {"$gt": 1}}}
            and terminal in ({"$out": "aggregate_out"}, {"$merge": {"into": "aggregate_merge"}}),
            "published output stages")
    create = {"create": c.collection}
    c.call("write_command_with_opts", {"command": create}, ("client.write_command",), [create], reply=ok())
    target = Client(c.name + "_output")
    stages[-1] = {"$out": target.collection} if "$out" in terminal else {"$merge": {"into": target.collection}}
    command = {"aggregate": c.collection, "pipeline": stages, "cursor": {}}
    c.call("aggregate", {"pipeline": stages, "opts": {}}, (OUTPUT,), [command])
    cursor = Contains({"id": Long(0), "firstBatch": []})
    c.calls[-1] = inject(c.calls[-1], OUTPUT, ok(cursor=cursor), success=False, error=issue(), rows=[])
    target.find({}, sort={"_id": 1})
    c.calls.extend(target.calls)


def collection(c, name, args):
    require(name == "bulkWrite" and set(args) == {"requests"}, "one collection bulk")
    model, = args["requests"]
    doc = model["insertOne"]["document"]
    require(model == {"insertOne": {"document": doc}}, "one insert")
    c.append("insert", doc=doc, opts={})
    command = {"insert": c.collection, "documents": [write_document(doc, 0)],
               "ordered": True, "writeConcern": {"w": 1}}
    step = Call((), "insert", {"api": "mongoc_bulk_operation_execute"}, Contains({"events": [event(command)]}))
    reply = Contains({"nInserted": 1, "nMatched": 0, "nModified": 0, "nUpserted": 0, "nRemoved": 0,
                      "writeErrors": [], "writeConcernErrors": [ERROR]}, ("upserted",))
    c.calls.append(inject(step, BATCH, ok(n=Number(1, True)), server=Long(0), reply=reply, **issue().fields))
    c.record("destroy", "batch")
    readback(c, [doc])


def client_bulk(c, name, args):
    require(name == "clientBulkWrite" and set(args) == {"models"}, "one client bulk")
    item, = args["models"]
    doc = item["insertOne"]["document"]
    require(item == {"insertOne": {"namespace": DATABASE + ".coll", "document": doc}}, "client bulk namespace")
    ns = item["insertOne"]["namespace"] = "contract." + c.collection
    command = {"bulkWrite": 1, "ordered": True, "errorsOnly": True,
               "ops": [{"insert": 0, "document": write_document(doc, 0)}], "nsInfo": [{"ns": ns}]}
    started = {"database": "admin", "name": "bulkWrite", "command": Contains(command)}
    step = Call((), "bulkWrite", {"api": "mongoc_bulkwrite_execute", **args}, Contains({"events": [started]}))
    issue = {"code": ERROR["code"], "message": ERROR["errmsg"], "details": {}}
    exc = {"topLevelError": False, "writeErrors": {}, "writeConcernErrors": {"0": issue}}
    counts = {name: int(name == "inserted") for name in ("inserted", "matched", "modified", "upserted", "deleted")}
    result = {key + "Count": Long(value) for key, value in counts.items()}
    raw = {"n" + key.title(): Number(value, True) for key, value in counts.items()}
    original = ok(nErrors=Number(0, True), cursor=Contains({"id": Long(0), "firstBatch": []}), **raw)
    c.calls.append(inject(step, BULK, original, success=False, result=result, exception=exc))
    readback(c, [doc])


def compile_program(row):
    require(set(row) == {"suite", "testIndex", "operation", "arguments", "command", "concern"}
            and row["suite"] in SUITES and row["concern"] == ERROR and type(row["testIndex"]) is int,
            "published acknowledgement inputs")
    suite = row["suite"]
    base = "ack_" + suite.lower() + "_" + str(row["testIndex"])
    constructor = CollectionBulk if suite == "bulkWrite" else AtomicClient
    c = constructor(base)
    operation = {"crud": writes, "findAndModify": modify, "aggregate": aggregate,
                 "bulkWrite": collection, "client-bulkWrite": client_bulk}[suite]
    operation(c, row["operation"], deepcopy(row["arguments"]))
    plan = Client.finish(c)
    call, = (s for s in plan.steps if INJECT in s.rules)
    require(call.command == row["command"], "fault command matches high-level operation")
    return plan
