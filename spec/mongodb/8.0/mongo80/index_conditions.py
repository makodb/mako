"""Membership and TTL metadata for single-key indexes on ordinary collections."""

from .predicate import predicate
from .query import fields
from .terms import Contains, Millis, Number, fail, require


def partial_filter(expr):
    require(type(expr) is dict and expr, "nonempty partial filter")
    for field, clause in expr.items():
        if field in ("$and", "$or"):
            require(type(clause) is list and clause, "array of partial filters")
            for child in clause:
                partial_filter(child)
        else:
            require(not field.startswith("$"), "expected field or conjunction or disjunction")
            if type(clause) is dict:
                allowed = {"$eq", "$gt", "$gte", "$lt", "$lte", "$type", "$exists", "$in"}
                require(clause and set(clause) <= allowed and clause.get("$exists", True) is True,
                        "partial filter operators")
    return predicate(expr, set())


def membership(spec):
    if "partialFilterExpression" in spec:
        return partial_filter(spec["partialFilterExpression"])
    if spec.get("sparse"):
        key, = spec["key"]
        return lambda row: key in row
    return lambda row: True


def in_range(seconds):
    require(type(seconds) is int, "whole seconds")
    return 0 <= seconds <= 2**31 - 1


def retained(row, path):
    # No clock or scheduler in this profile. The supported dates begin in 2100.
    actual = row.get(path)
    candidates = actual if type(actual) is list else [actual]
    require(all(type(v) is not Millis or v.value >= 4102444800000 for v in candidates),
            "expiration during the history is outside this profile")


def validate(indexes, definition, data, rules):
    path, = definition["key"]
    if "partialFilterExpression" in definition:
        if "sparse" in definition or path == "_id":
            rules.add("partial.incompatible")
            return fail()
        partial_filter(definition["partialFilterExpression"])
        rules.add("partial.build")
    if "expireAfterSeconds" in definition:
        if not in_range(definition["expireAfterSeconds"]) or path == "_id":
            rules.add("ttl.invalid")
            return fail()
        for row in data.values():
            retained(row, path)
        for old in indexes.values():
            if old["key"] == definition["key"] and old != definition:
                require(old["name"] == definition["name"]
                        and {**old, "expireAfterSeconds": definition["expireAfterSeconds"]} == definition,
                        "only TTL interval differs")
                rules.add("ttl.conflict")
                return fail()
        rules.add("ttl.create")
    return None


def change(indexes, data, arg, rules):
    locator = "name" if "name" in arg else "keyPattern"
    fields(arg, [locator, "expireAfterSeconds"])
    field = "name" if locator == "name" else "key"
    matches = [s for s in indexes.values() if s[field] == arg[locator]]
    require(len(matches) == 1 and matches[0]["name"] != "_id_", "existing secondary index")
    definition, = matches
    path, = definition["key"]
    require(set(definition) <= {"key", "name", "expireAfterSeconds"}
            and type(definition["key"][path]) is int, "ordinary index")
    new = arg["expireAfterSeconds"]
    if not in_range(new):
        rules.add("ttl.range")
        return fail()
    for row in data.values():
        retained(row, path)
    old = definition.get("expireAfterSeconds")
    require(new != old, "change TTL interval")
    definition["expireAfterSeconds"] = new
    result = {"ok": Number(1), "expireAfterSeconds_new": Number(new)}
    if old is not None:
        rules.add("ttl.change")
        result["expireAfterSeconds_old"] = Number(old)
        return Contains(result)
    rules.add("ttl.convert")
    return Contains(result, ("expireAfterSeconds_old",))
