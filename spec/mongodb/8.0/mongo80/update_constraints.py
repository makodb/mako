"""Update modifiers, successful command envelopes and indexed item failures."""

from .operator_trials import WIRE, Rejection, Subject, population
from .terms import Contains, Kind, Number, OneOf, require, same_pattern


ROW = {"_id": 1, "n": 4, "s": "text", "items": [2, 3, 3], "obj": {"p": 1},
       "data": [{"p": 2}, {"p": 7}, {"p": 9}], "old": 5}


def statement(update, query=None, **options):
    return {"q": {"_id": 1} if query is None else query, "u": update, **options}


def change(name, field, value, **options):
    return statement({name: {field: value}}, **options)


def fields():
    for name in ("$inc", "$mul"):
        valid = change(name, "n", 2)
        code = 14 if name == "$inc" else None
        for label, amount in (("text", "two"), ("array", [2]), ("object", {"v": 2})):
            yield name, label, valid, change(name, "n", amount), "limits.amount", code
        yield name, "value", valid, change(name, "s", 2), "limits.amount", code

    for name, value in (("$set", 9), ("$unset", True)):
        yield name, "identifier", change(name, "old", value), change(name, "_id", value), "limits.immutable", 66
    yield "$set", "scalar", change("$set", "obj.p", 2), change("$set", "s.p", 2), "path.invalid", 28
    for name, value in (("$min", 1), ("$max", 9), ("$setOnInsert", 5)):
        options = {"query": {"_id": 2}, "upsert": True} if name == "$setOnInsert" else {}
        control = statement({"$inc": {"n": 2}, name: {"old": value}}, **options)
        conflict = statement({"$inc": {"n": 2}, name: {"n": value}}, **options)
        yield name, "overlap", control, conflict, "limits.overlap", 40

    for label, value in (("empty", {}), ("unknown", {"bad": 3}), ("array", {"or": [1]}),
                         ("text", {"or": "1"}), ("double", {"or": 1.0})):
        yield "$bit", label, change("$bit", "n", {"or": 3}), change("$bit", "n", value), "limits.bit", None
    for label, value in (("date", "date"), ("clock", "timestamp")):
        valid = statement({"$currentDate": {"last": True, "now": {"$type": value}}})
        invalid = statement({"$currentDate": {"other": True, "bad": {"$type": value.capitalize()}}})
        yield "$currentDate", label, valid, invalid, "date.reject", None
    for label, src, dest in (("same", "fresh", "fresh"), ("down", "obj", "obj.p"),
                             ("up", "obj.p", "obj"), ("from", "items.$", "v"), ("to", "fresh", "items.$")):
        yield "$rename", label, change("$rename", "old", "fresh"), change("$rename", src, dest), "limits.rename", 2


def arrays():
    for name, field, arg, code in (("$addToSet", "tags", 4, 2), ("$push", "items", 4, 2),
                                   ("$pull", "items", 2, 2), ("$pullAll", "items", [2], 2),
                                   ("$pop", "items", 1, 14)):
        yield name, "target", change(name, field, arg), change(name, "s", arg), "limits.target", code
    for label, value in (("zero", 0), ("fraction", 1.1), ("boolean", True), ("array", [1]), ("text", "1")):
        yield "$pop", label, change("$pop", "items", 1), change("$pop", "items", value), "limits.pop", 9
    for label, value in (("single", 1), ("object", {"v": 1}), ("boolean", True), ("text", "a")):
        yield "$pullAll", label, change("$pullAll", "items", [2]), change("$pullAll", "items", value), "limits.pull", 2

    for name, field, code in (("$push", "items", 2), ("$addToSet", "tags", 14)):
        control = change(name, field, {"$each": [4]})
        bad = change(name, field, {"$each": 4})
        yield "$each", name[1:], control, bad, "limits.each", code
        extra = change(name, field, {"$each": [4], "extra": True})
        yield name, "extra", control, extra, "limits.each", 2
    for name, valid, values in (("$position", 1, (("object", {}), ("fraction", 1.5))),
                                ("$slice", 2, (("object", {}), ("fraction", 1.5), ("array", []), ("text", "1"))),
                                ("$sort", 1, (("array", []), ("empty", {}), ("path", {"": 1}), ("order", {"a": 2})))):
        for label, bad in values:
            control = change("$push", "items", {"$each": [1], name: valid})
            rejected = change("$push", "items", {"$each": [1], name: bad})
            yield name, label, control, rejected, "limits.push", 2


def positions():
    control = change("$set", "items.$", 4, query={"items": 3})
    yield "$", "unmatched", control, change("$set", "items.$", 4), "limits.position", 2
    yield "$", "repeated", control, change("$set", "items.$.a.$", 4, query={"items": 3}), "limits.position", 2
    for label, field in (("missing", "absent"), ("scalar", "s")):
        yield "$[]", label, change("$inc", "items.$[]", 1), change("$inc", field + ".$[]", 1), "limits.array_path", 2
        filters = [{"item.p": {"$gte": 7}}]
        valid = change("$inc", "data.$[item].p", -1, arrayFilters=filters)
        bad = change("$inc", field + ".$[item].p", -1, arrayFilters=filters)
        yield "$[<identifier>]", label, valid, bad, "limits.array_path", 2


def cases(*, driver):
    for family in (fields, arrays, positions):
        for name, label, control, bad, rule, code in family():
            target = Subject("update", name, label)
            m = population(target, [ROW], driver=driver)
            m.issue({"update": m.collection, "updates": [control]})
            result = m.steps[-1].expect.fields
            require(result["ok"] == Number(1) and result["n"] == Number(1, True)
                    and "writeErrors" not in result and not same_pattern(bad, control),
                    "one successful control update")
            cmd = {"update": m.collection, "updates": [bad], "$db": m.database}
            yield item_failure(m, target, cmd, rule, code)


def item_error(code):
    if type(code) is tuple:
        require(len(set(code)) == len(code) >= 2 and all(type(n) is int and n > 0 for n in code),
                "distinct positive item codes")
        code = OneOf(code)
    reason = Contains({"index": Number(0, True), "code": code or Kind.POSITIVE, "errmsg": Kind.NONEMPTY})
    zero = Number(0, True)
    return Contains({"ok": Number(1), "n": zero, "nModified": zero, "writeErrors": [reason]},
                    ("writeConcernError", "upserted", "cursor", "code", "errmsg"))


def item_failure(m, target, cmd, rule, code):
    reply = item_error(code)
    m.steps.append(Rejection((*WIRE, "limits.item", rule), cmd, reply, subject=target))
    m.issue({"find": m.collection, "filter": {}, "sort": {"_id": 1}})
    return m.finish()
