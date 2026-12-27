"""Storage controls for client-side schemas, predicates and invalid writes."""

from dataclasses import replace

from . import classic as c, classic_live as local, classic_predicates as p, classic_special, queryable as q
from .terms import Bag, Bind, Code, Contains, Kind, Timestamp, ok, require


OTHER = "coll_with_encrypted_id"
UNMAPPED = "client.classic_ordinary_schema"
PREDICATE = "client.classic_ordinary_query"
CHECK = "client.classic_ordinary_validation"
SELECTION = {0: "text", 1: "where", 18: "update-array", 19: "identifier", 20: "array", 21: "timestamp", 22: "distinct"}


def schema_control(boolean):
    doc = {"_id": 1, "encrypted_null": True} if boolean else classic_special.row("string0")
    event = q.event({"insert": q.COLL, "ordered": True, "documents": [doc]})
    call = q.call(UNMAPPED, "mongoc_collection_insert_one", database=q.DB, collection=q.COLL,
                  document=doc, plain=True, events=[event],
                  result={"reply": Contains({"insertedCount": 1, "insertedId": 1}, ("writeErrors",))})
    steps = [q.plain(), replace(classic_special.create(q.COLL), rules=(UNMAPPED,)), call,
             replace(q.find({}, [doc], plain=True), rules=(UNMAPPED,))]
    return q.finish("control-schema-" + ("boolean" if boolean else "string"), steps)


def query(i, docs):
    if i == 22:
        command = {"distinct": q.COLL, "key": "encrypted_w_altname", "query": {}}
        return q.call(PREDICATE, "mongoc_database_command_simple", database=q.DB, command=command, plain=True,
                      events=[q.event(command)], result={"reply": ok(values=[])})
    if i == 1:
        cond = {"$where": Code("function() { return true }")}
        return replace(q.find(cond, Bag(docs), plain=True), rules=(PREDICATE,))
    require(i == 0, "only the published text predicate")
    op = q.find({"$text": {"$search": "search text"}}, [], plain=True)
    error = Contains({"domain": "server", "code": Kind.POSITIVE, "message": Kind.NONEMPTY})
    return replace(op, rules=(PREDICATE,), expect=Contains({"success": False, "events": op.expect.fields["events"],
                                                           "error": error, "rows": []}))


def identifier_collection():
    schema = {"properties": {"_id": c.property_rule(c.DEFAULT_ID)}}
    options = {"validator": {"$jsonSchema": schema}}
    event = q.event({"create": OTHER, **options})
    return q.call(CHECK, "mongoc_database_create_collection", database=q.DB, collection=OTHER, plain=True,
                  opts=options, events=[event], result={"name": OTHER})


def write(i):
    coll = OTHER if i == 19 else q.COLL
    if i == 18:
        args = p.modifier("$set", [1, 2], c.FIELD)
        event = q.event(local.update_command(args["filter"], args["update"]))
        method = "update_one"
        counts = {"matchedCount": 0, "modifiedCount": 0, "upsertedCount": 0}
    else:
        doc = {19: {"_id": 1}, 20: {c.FIELD: ["123", "456"]}, 21: {"random": Timestamp(0)}}[i]
        args = {"document": doc}
        sent = doc if i == 19 else {"_id": Bind("generated", Kind.OBJECT_ID), **doc}
        event = q.event({"insert": coll, "documents": [sent], "ordered": True})
        method = "insert_one"
        counts = {"insertedCount": 0}
    call = q.call(CHECK, "mongoc_collection_" + method, database=q.DB, collection=coll, plain=True,
                  events=[event], **args)
    item = Contains({"index": 0, "code": 121, "errmsg": Kind.NONEMPTY})
    reply = Contains({**counts, "writeErrors": [item]}, ("insertedId", "upsertedId"))
    error = Contains({"domain": "server", "code": 121, "message": Kind.NONEMPTY})
    return replace(call, expect=Contains({"success": False, "events": [event], "error": error, "reply": reply}))


def program(i, inputs):
    require(i in SELECTION, "a separate server operation")
    rows = p.initial(inputs)
    steps = list(p.seed(rows))
    if i == 19:
        steps.append(identifier_collection())
    if i in (0, 1, 22):
        steps.append(query(i, rows))
        rule = PREDICATE
    else:
        steps.append(write(i))
        rule = CHECK
    if i == 19:
        steps.append(q.call(CHECK, "mongoc_collection_find_with_opts", database=q.DB, collection=OTHER, plain=True,
                            filter={}, events=[q.event({"find": OTHER, "filter": {}})], result={"rows": []}))
    steps.append(replace(q.find({}, Bag(rows), plain=True), rules=(rule,)))
    return q.finish("control-restriction-" + SELECTION[i], steps)


def histories(inputs):
    return [schema_control(False), schema_control(True), *(program(i, inputs) for i in SELECTION)]
