"""Finite recursive joins with unordered results and first-discovery depth."""

from copy import deepcopy

from .expressions import ExpressionFailure, value
from .predicate import NUMBERS, equals, predicate
from .query import fields, simple
from .terms import Bag, Long, require


def frontier(raw, rules):
    if type(raw) is list:
        rules.add("graph.arrays")
        keys = raw
    else:
        keys = [raw]
    require(all(type(k) in (int, str) for k in keys), "simple recursive search keys")
    return keys


def expand(arg, rows, rules, scope, sources):
    fields(arg, ["from", "startWith", "connectFromField", "connectToField", "as"],
           ["maxDepth", "depthField", "restrictSearchWithMatch"])
    collection = simple(arg["from"])
    require(type(sources) is dict and type(sources.get(collection)) is list, "known graph source")
    source = sources[collection]
    edge, key, result = (simple(arg[k]) for k in ("connectFromField", "connectToField", "as"))
    require(all(type(d) is dict and type(d.get("_id")) is int and type(d.get(key)) in (int, str)
                for d in source), "integer IDs and present scalar destination keys")
    require(len({d["_id"] for d in source}) == len(source), "unique foreign IDs")
    require(all(result not in doc for doc in rows), "fresh array field")
    limit = len(source)
    if "maxDepth" in arg:
        n = arg["maxDepth"]
        require(type(n) in NUMBERS and abs(n) <= 2**31, "bounded numeric recursion limit")
        if n < 0 or n != int(n):
            raise ExpressionFailure("graph.invalid_depth")
        rules.add("graph.limit")
        limit = min(int(n), limit)
    depth_field = None
    if "depthField" in arg:
        depth_field = simple(arg["depthField"])
        require(all(depth_field not in doc for doc in source), "fresh depth field")
        rules.add("graph.depth")
    if "restrictSearchWithMatch" in arg:
        rules.add("graph.filter")
        allowed = predicate(arg["restrictSearchWithMatch"], rules)
        source = [d for d in source if allowed(d)]

    def walk(start):
        active = frontier(start, rules)
        found = {}
        for depth in range(limit + 1):
            if not active:
                break
            following = []
            for doc in source:
                if not any(equals(doc[key], k) for k in active):
                    continue
                if doc["_id"] in found:
                    rules.add("graph.visited")
                    continue
                match = deepcopy(doc)
                if depth_field:
                    match[depth_field] = Long(depth)
                found[doc["_id"]] = match
                if edge in doc and depth < limit:
                    following.extend(frontier(doc[edge], rules))
            active = following
        return Bag(list(found.values()))

    return [{**row, result: walk(value(arg["startWith"], row, rules, scope))} for row in rows]
