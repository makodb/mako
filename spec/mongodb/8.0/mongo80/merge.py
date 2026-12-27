"""Finite $merge decisions over disjoint, unsharded collections."""

from copy import deepcopy

from . import expressions, writes
from .query import fields, simple
from .terms import require


def settings(arg):
    spec = {"into": arg} if type(arg) is str else arg
    fields(spec, ["into"], ["on", "whenMatched", "whenNotMatched", "let"])
    key = spec.get("on", "_id")
    if type(key) is list:
        require(len(key) == 1, "one merge key")
        key = key[0]
    simple(key)
    matched = spec.get("whenMatched", "merge")
    missing = spec.get("whenNotMatched", "insert")
    require(type(matched) is list or matched in ("replace", "keepExisting", "merge", "fail"),
            "unknown whenMatched")
    require(missing in ("insert", "discard", "fail"), "unknown whenNotMatched")
    require("let" not in spec or type(matched) is list and type(spec["let"]) is dict, "pipeline variables")
    return spec, key, matched, missing


def combine(existing, incoming, action, spec, rules):
    if type(action) is list:
        rules.add("merge.pipeline")
        if "let" in spec:
            rules.add("merge.variables")
            scope = expressions.bindings(spec["let"], incoming, rules, {})
        else:
            scope = {"new": incoming}
        return writes.pipeline(action, set(), scope)(existing)
    if action == "keepExisting":
        rules.add("merge.keep")
        return existing
    if action == "replace":
        rules.add("merge.replace")
        return {"_id": existing["_id"], **incoming}
    require(action == "merge", "matched mode")
    rules.add("merge.combine")
    return {**existing, **incoming}


def apply(rows, arg, catalog, current, bypass, rules):
    spec, key, matched, missing = settings(arg)
    rules.add("stage.merge")
    require(not catalog.default_collation, "simple merge collation")
    if matched == "keepExisting" and missing == "discard":
        rules.add("merge.inert")
        return False, current, catalog.exists
    if key != "_id":
        rules.add("merge.on")
        if not any(index.get("unique") and list(index["key"]) == [key] and "collation" not in index
                   for index in catalog.indexes.values()):
            rules.add("merge.index")
            return False, current, catalog.exists
    require(all(type(r.get(key)) in (int, str) for r in current.values()), "present target keys")
    require(all(type(r.get(key)) in (int, str) for r in rows), "present source keys")
    require(len({r[key] for r in rows}) == len(rows), "independent input keys")
    if "fail" in (matched, missing):
        require(len(rows) == 1 and catalog.exists, "isolated failure only")
    candidate = deepcopy(current)
    successful = True
    by_key = {r[key]: r for r in candidate.values()}
    reject = catalog.constraint(candidate, set(), bypass)
    for row in rows:
        existing = by_key.get(row[key])
        action = missing if existing is None else matched
        if action == "fail":
            rules.add("merge.fail")
            return False, candidate, catalog.exists
        if existing is None:
            if action == "discard":
                rules.add("merge.discard")
                continue
            rules.add("merge.insert")
            result = row
        else:
            result = combine(existing, row, action, spec, rules)
            require(result.get(key) == existing[key], "unchanged on key")
            if result.get("_id") != existing["_id"]:
                require(len(rows) == 1, "single identifier conflict")
                rules.add("merge.immutable")
                return False, current, catalog.exists
            if action == "keepExisting":
                continue
        writes.validate(result)
        require(type(result.get("_id")) is int, "explicit merge identity")
        require(existing is not None or result["_id"] not in candidate, "unique merge identity")
        violation = reject(result)
        if violation:
            require(violation.code == 121 and catalog.exists, "strict validation errors only")
            rules.add("merge.constraint")
            successful = False
            continue
        candidate[result["_id"]] = deepcopy(result)
    return successful, candidate, catalog.exists or bool(candidate)
