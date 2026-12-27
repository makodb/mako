"""Literal storage names and restrictions within the document identifier."""

from dataclasses import replace

from . import collection_bulk
from .atomic_client import AtomicClient
from .client import Client, ComparedCall, example_call
from .terms import Contains, History, IfPresent, Kind, Long, Number, Step, ok, require


SUFFIX = "-dots_and_dollars"
METHODS = ("insertOne", "insertMany", "replaceOne", "updateOne", "updateMany",
           "findOneAndReplace", "findOneAndUpdate")
BULK = ("insertOne", "replaceOne", "updateOne", "updateMany")


def identifier_fields():
    """A subdocument called _id is special only at the top level."""
    for name, identifier, extra, reject in (
            ("dot", {"a.b": 1}, {}, False),
            ("dollar", {"$b": 1}, {}, True),
            ("sibling", {"a": 1, "$b": 1}, {}, True),
            ("deep", {"a": {"$b": 1}}, {"x": 1}, True),
            ("inner", 1, {"a": {"_id": {"$b": 1}}}, False),
            ("ordinary", 1, {"$valid": 1, "a": {"a.b": 1}}, False)):
        document = {"_id": identifier, **extra}
        collection = "field_" + name
        insert = {"insert": collection, "documents": [document], "$db": "contract"}
        read = {"find": collection, "filter": {}, "$db": "contract"}
        rules = ("wire.frame", "wire.body", "wire.bson", "stored.fields")
        if reject:
            item = Contains({"index": Number(0, True), "code": Number(52, True), "errmsg": Kind.NONEMPTY})
            result = Contains({"ok": Number(1), "n": Number(0, True), "writeErrors": [item]},
                              ("writeConcernError",))
        else:
            result = ok(n=Number(1, True))
        data = ok(cursor=Contains({"ns": "contract." + collection, "id": Long(0),
                                   "firstBatch": [] if reject else [document]}))
        yield History("identifier_" + name, (Step(rules, insert, result), Step(rules, read, data)))


def embedded_id(c, document):
    # The int-keyed collection machine has no generic BSON-key equivalence
    # relation. Keep this case to one insert and one unfiltered read.
    require(set(document) == {"_id"} and not c.data and not c.calls,
            "isolated document-valued identifier")
    key, = document["_id"]
    require(key in ("$a", "a.b") and type(document["_id"][key]) is int, "known identifier subfield")
    cmd = {"insert": c.collection, "documents": [document]}
    args = {"document": document}
    if key.startswith("$"):
        issue = Contains({"domain": "server", "code": Number(52, True), "message": Kind.NONEMPTY})
        item = Contains({"index": 0, "code": Number(52, True), "errmsg": Kind.NONEMPTY})
        reply = Contains({"insertedCount": 0, "writeErrors": [item]}, ("insertedId",))
        c.call("insert_one", args, ("client.id_dollar",), [cmd], success=False, error=issue, reply=reply)
        rows, rule = [], "client.id_dollar"
    else:
        reply = Contains({"insertedCount": 1, "insertedId": document["_id"]}, ("writeErrors",))
        c.call("insert_one", args, ("client.id_dotted",), [cmd], reply=reply)
        rows, rule = [document], "client.id_dotted"
    c.call("find_with_opts", {"filter": {}, "opts": {}}, ("client.find", rule),
           [{"find": c.collection, "filter": {}}], rows=rows)
    if rule == "client.id_dotted":
        item = Contains({"index": 0, "code": Kind.POSITIVE, "errmsg": Kind.NONEMPTY})
        issue = Contains({"domain": "server", "code": Kind.POSITIVE, "message": Kind.NONEMPTY})
        failure = Contains({"insertedCount": 0, "writeErrors": [item]}, ("insertedId",))
        public = (Contains({"success": False, "error": issue, "reply": failure}),
                  Contains({"success": True, "rows": []}, ("error",)))
        c.calls = [ComparedCall.alongside(call, "client.id_restriction", check)
                   for call, check in zip(c.calls, public, strict=True)]
    return c.finish()


def published(item):
    require(set(item) == {"suite", "testIndex", "documents", "arguments"}, "only published inputs")
    suite, args = item["suite"], item["arguments"]
    require(suite.endswith(SUFFIX), "literal key program")
    operation = suite.removesuffix(SUFFIX)
    bulk = operation.startswith("bulkWrite-")
    method = operation.removeprefix("bulkWrite-")
    require(method in (BULK if bulk else METHODS), "supported stored name method")
    rules = ["client.stored_key"]
    if method in ("updateOne", "updateMany", "findOneAndUpdate"):
        rules.append("client.literal_update")
    if bulk:
        request, = args["requests"]
        require(list(request) == [method], "bulk method must agree with suite")
        plan = collection_bulk.published(item)
        return replace(plan, steps=tuple(
            replace(s, rules=(*s.rules, *rules)) if s.request["api"] == collection_bulk.PREFIX + "execute" else s
            for s in plan.steps))

    c = AtomicClient("stored_" + method + "_" + str(item["testIndex"]))
    if item["documents"]:
        c.insert(item["documents"], many=True)
    if method == "insertOne" and type(args["document"].get("_id")) is dict:
        require(set(args) == {"document"}, "no identifier options")
        return embedded_id(c, args["document"])
    if method.startswith("findOneAnd"):
        c.modify(method, args)
    else:
        example_call(c, method, args)
    step = c.calls.pop()
    result = dict(step.expect.fields)
    if method.startswith("findOneAnd"):
        event, = result["events"]
        command = event["command"]
        event["command"] = replace(command, fields={**command.fields, "new": IfPresent(False)})
    if method == "insertMany":
        reply = result["reply"]
        ids = {str(i): d["_id"] for i, d in enumerate(args["documents"])}
        result["reply"] = replace(reply, fields={**reply.fields, "insertedIds": IfPresent(ids)})
    c.calls.append(replace(step, rules=(*step.rules, *rules), expect=replace(step.expect, fields=result)))
    c.find({}, sort={"_id": 1})
    return c.finish()


def access():
    c = Client("stored_access")
    c.insert([{"_id": 1, "a.b": 4, "$a": 7, "nested": {"a.b": 8}}])
    c.aggregate([{"$project": {"dotted": {"$getField": "a.b"},
                               "dollar": {"$getField": {"field": {"$literal": "$a"}, "input": "$$ROOT"}},
                               "literalChild": {"$getField": {"field": "a.b", "input": "$nested"}},
                               "path": "$a.b"}}])
    plan = c.finish()
    return replace(plan, steps=tuple(replace(s, rules=(*s.rules, "client.key_lookup")) for s in plan.steps))


def histories(inputs):
    for item in inputs:
        yield published(item)
    yield access()
