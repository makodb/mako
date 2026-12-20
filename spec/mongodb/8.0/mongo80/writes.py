"""Sequential acknowledged writes over a collection keyed by int32 _id."""

from copy import deepcopy
from math import isfinite

from .query import fields, literal, predicate, simple
from .terms import Binary, Contains, Kind, Long, Millis, Number, ObjectId, ok, require


def validate(value):
    if type(value) is dict:
        for key, item in value.items():
            simple(key)
            validate(item)
    elif type(value) is list:
        for item in value:
            validate(item)
    elif type(value) is float:
        require(isfinite(value), "non-finite doubles are outside this domain")
    elif type(value) is ObjectId:
        require(len(value.data) == 12, "ObjectId length")
    elif type(value) is Binary:
        require(value.subtype == 0, "generic binary only")
    elif type(value) is Millis:
        require(-(2**63) <= value.value < 2**63, "datetime range")
    elif value is not None and type(value) is not Long:
        literal(value)


def insert(data, request, rules):
    fields(request, ["insert", "documents"], ["ordered"])
    docs = request["documents"]
    ordered = request.get("ordered", True)
    require(type(docs) is list and docs and type(ordered) is bool, "nonempty acknowledged insert")
    for row in docs:
        require(type(row) is dict and type(row.get("_id")) is int, "explicit int32 _id required")
        validate(row)
    rules.add("insert.batch")
    existing = set(data)
    errors = []
    n = 0
    for index, row in enumerate(docs):
        if row["_id"] in data:
            require(ordered or row["_id"] in existing, "unordered conflicting insertions")
            rules.add("insert.ordered" if ordered else "insert.unordered")
            errors.append(Contains({"index": Number(index, True), "code": Number(11000, True),
                                    "errmsg": Kind.NONEMPTY}))
            if ordered:
                break
        else:
            data[row["_id"]] = deepcopy(row)
            n += 1
    if errors:
        return Contains({"ok": Number(1), "n": Number(n, True), "writeErrors": errors},
                        ("writeConcernError",))
    return ok(n=Number(n, True))


def modifications(update, rules):
    require(type(update) is dict and update, "expected modifiers")
    changed = set()
    for name, args in update.items():
        require(name in ("$set", "$unset", "$inc"), "unsupported modifier")
        require(type(args) is dict and args, "nonempty modifier document")
        rules.add("modify." + name[1:])
        for key, value in args.items():
            simple(key)
            require(key not in changed and key != "_id", "conflicting or immutable field")
            changed.add(key)
            if name == "$inc":
                require(type(value) is int, "int32 increments only")
            literal(value)

    def apply(row):
        result = dict(row)
        for name, args in update.items():
            for key, value in args.items():
                if name == "$inc":
                    current = row.get(key, 0)
                    require(type(current) is int, "int32 target required")
                    result[key] = literal(current + value)
                elif name == "$unset":
                    result.pop(key, None)
                else:
                    result[key] = value
        return result

    return apply


def same_doc(left, right):
    return left.keys() == right.keys() and all(
        type(v) is type(right[k]) and v == right[k] for k, v in left.items())


def update(data, request, rules):
    fields(request, ["update", "updates"])
    operations = request["updates"]
    require(type(operations) is list and operations, "expected nonempty updates")
    rules.add("update.counts")
    n = modified = 0
    inserted = []
    for index, op in enumerate(operations):
        fields(op, ["q", "u"], ["upsert", "multi"])
        multi, upsert = op.get("multi", False), op.get("upsert", False)
        require(type(multi) is bool and type(upsert) is bool, "boolean update options")
        match = predicate(op["q"], rules)
        apply = modifications(op["u"], rules)
        selected = [row for row in data.values() if match(row)]
        require(multi or len(selected) <= 1, "single update requires unique selection")
        if multi:
            rules.add("update.multi")
        if upsert:
            fields(op["q"], ["_id"])
            require(type(op["q"]["_id"]) is int, "upsert requires int32 _id equality")
            rules.add("update.upsert")
        if not selected and upsert:
            row = apply(op["q"])
            data[row["_id"]] = row
            n += 1
            inserted.append(Contains({"index": Number(index, True), "_id": row["_id"]}))
        for row in selected:
            new = apply(row)
            data[row["_id"]] = new
            n += 1
            modified += not same_doc(row, new)
    result = {"ok": Number(1), "n": Number(n, True), "nModified": Number(modified, True)}
    if inserted:
        result["upserted"] = inserted
    forbidden = ("writeErrors", "writeConcernError") + (() if inserted else ("upserted",))
    return Contains(result, forbidden)


def delete(data, request, rules):
    fields(request, ["delete", "deletes"])
    operations = request["deletes"]
    require(type(operations) is list and operations, "expected nonempty deletes")
    n = 0
    for op in operations:
        fields(op, ["q", "limit"])
        match = predicate(op["q"], rules)
        limit = op["limit"]
        require(type(limit) is int and limit in (0, 1), "delete limit must be zero or one")
        rules.add("delete.one" if limit else "delete.many")
        selected = [key for key, row in data.items() if match(row)]
        require(not limit or len(selected) <= 1, "single delete requires unique selection")
        for key in selected:
            del data[key]
        n += len(selected)
    return ok(n=Number(n, True))
