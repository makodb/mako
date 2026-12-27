"""Operations on public encrypted BSON under ordinary MongoDB command semantics."""

from dataclasses import replace

from . import classic as c, qe_validator as validator, queryable as q
from .terms import Bag, Contains, IfPresent, Kind, Long, OneOf, TextIncludes, ok, require


PLAIN = "unencrypted"
NEAR = "unable to find index"
ARRAY = "Array update operations not allowed on encrypted values"
NON_ARRAY = "Cannot apply array updates to non-array element " + c.FIELD
CONTROL = "client.classic_plain_filter"
WRITE = "client.classic_plain_update"
REJECT = "client.classic_array_update"
MODIFIERS = {"$addToSet": ["a"], "$inc": 1, "$mul": 1, "$max": 1, "$min": 1, "$currentDate": True,
             "$pop": 1, "$pull": 1, "$pullAll": [1], "$push": 1}
READ = "classic-predicate-controls"


def matches():
    yield "$bit", [{"$bits" + mode + value: 35} for mode in ("All", "Any") for value in ("Clear", "Set")]
    area = {"$geometry": {"type": "Polygon", "coordinates": [[[0, 0], [1, 0], [1, 1], [0, 0]]]}}
    yield "geo", [{"$near": [0, 0]}, {"$nearSphere": [0, 0]}, {"$geoIntersects": area}, {"$geoWithin": area}]
    yield "inequality", [{"$" + op: 1} for op in ("gt", "lt", "gte", "lte")]
    yield "other misc", [{"$mod": [3, 1]}, {"$regex": "pattern", "$options": ""}, {"$size": 2},
                         {"$eq": None}, {"$in": [None]}]


def counts(op, *, matched=1):
    changed = matched if op not in ("$pop", "$pull", "$pullAll") else 0
    return {"matchedCount": matched, "modifiedCount": changed, "upsertedCount": 0}


def modifier(op, value, field=PLAIN):
    return {"filter": {}, "update": {op: {field: value}}}


def positional(field=PLAIN, value=1):
    return {"filter": {field: value}, "update": {"$set": {field + ".$": value}}}


def array_filter():
    return {**modifier("$set", 1, c.FIELD + ".$[i].x"), "arrayFilters": [{"i.x": 1}]}


def initial(inputs):
    values = q.vault.decoded(inputs[0]["classicAWS"]["equal"])
    require(len(values) == 3 and all(Kind.ENCRYPTED.accepts(v) for v in values), "public equality examples")
    return [{"_id": i + 1, c.FIELD: values[i]} for i in (0, 1)]


def seed(rows):
    yield q.plain()
    yield c.create(validator.schema())
    command = {"insert": q.COLL, "documents": rows, "ordered": True}
    yield q.call(CONTROL, "mongoc_collection_insert_many", database=q.DB, collection=q.COLL, documents=rows,
                 plain=True, events=[q.event(command)], result={"reply": Contains({"insertedCount": len(rows)})})

def read_control(cond, rows):
    operator = next(iter(cond))
    docs = rows if operator in ("$eq", "$in") else []
    step = q.find({PLAIN: cond}, Bag(docs), plain=True)
    result = step.expect
    if operator in ("$near", "$nearSphere"):
        issue = Contains({"domain": "server", "message": TextIncludes((NEAR,))})
        result = Contains({"events": result.fields["events"], "success": False, "error": issue, "rows": []})
    return replace(step, rules=(CONTROL,), expect=result)


def change(op):
    if op == "$":
        args = positional()
    elif op == "array":
        args = array_filter()
    else:
        args = modifier(op, MODIFIERS[op])
    opts = {"arrayFilters": args["arrayFilters"]} if "arrayFilters" in args else {}
    statement = Contains({"q": args["filter"], "u": args["update"], "multi": IfPresent(False),
                          "upsert": IfPresent(False), **opts})
    command = {"update": q.COLL, "ordered": True, "updates": [statement]}
    reply = Contains(counts(op, matched=0 if op == "$" else 1), ("upsertedId",))
    step = q.call(REJECT if op == "array" else WRITE, "mongoc_collection_update_one", database=q.DB,
                  collection=q.COLL, filter=args["filter"], update=args["update"], opts=opts,
                  plain=True, events=[q.event(command)], result={"reply": reply})
    if op != "array":
        return step
    issue = Contains({"domain": "server", "code": 2, "message": TextIncludes((NON_ARRAY,))})
    item = Contains({"index": 0, "code": 2, "errmsg": TextIncludes((NON_ARRAY,))})
    return replace(step, expect=Contains({"success": False, "error": issue, "events": step.expect.fields["events"],
                                         "reply": Contains({"writeErrors": [item]})}))


def after(op, rows):
    def cursor(expected):
        return ok(cursor=Contains({"id": Long(0), "ns": q.NAMESPACE, "firstBatch": Bag(expected)}))

    if op in ("$", "array", "$pop", "$pull", "$pullAll"):
        reply = cursor(rows)
    else:
        result = {"$currentDate": Kind.WALL_TIME, "$mul": 0, "$addToSet": [["a"]], "$push": [1]}.get(op, 1)
        # No sort on updateOne. Either of the two records may be selected.
        reply = OneOf(tuple(cursor([dict(row, **{PLAIN: result}) if i == selected else row
                                     for i, row in enumerate(rows)]) for selected in (0, 1)))
    cmd = {"find": q.COLL, "filter": {}}
    return q.call(REJECT if op == "array" else WRITE, "mongoc_database_command_simple", database=q.DB,
                  plain=True, events=[q.event(cmd)], command=cmd, result={"reply": reply})


def name(op):
    return "classic-modifier-" + (op[1:].lower() if op != "$" and op.startswith("$")
                                  else "positional" if op == "$" else op)


def histories(inputs):
    rows = initial(inputs)
    reads = [read_control(cond, rows) for _, terms in matches() for cond in terms]
    end = replace(q.find({}, Bag(rows), plain=True), rules=(CONTROL,))
    plans = [q.finish(READ, [*seed(rows), *reads, end])]
    for op in (*MODIFIERS, "array", "$"):
        plans.append(q.finish(name(op), [*seed(rows), change(op), after(op, rows)]))
    return plans
