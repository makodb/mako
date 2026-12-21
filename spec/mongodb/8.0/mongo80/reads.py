"""Finite options on a standalone, single-key integer find."""

from . import bitwise, collation, expressions, fulltext, geo_near, projection, query
from .terms import Bind, Kind, Ref, require


def hinted_keys(indexes, hint):
    for spec in indexes.values():
        if hint in (spec["name"], spec["key"]) and not spec.get("hidden"):
            require("partialFilterExpression" not in spec, "partial index hint outside this profile")
            keys = spec["key"]
            require(len(keys) == 1 and type(next(iter(keys.values()))) is int
                    and next(iter(keys.values())) == 1, "ascending key")
            return next(iter(keys))
    return None


def select(rows, request, rules, indexes, identifiers=None, default=None):
    """Return None only for explicitly modeled planning errors."""
    options = ("filter", "sort", "skip", "limit", "projection", "batchSize", "singleBatch",
               "hint", "min", "max", "returnKey", "showRecordId", "let", "maxTimeMS", "allowDiskUse", "collation")
    query.fields(request, ["find"], options)
    mode = collation.operation(request, default, rules)
    require(not mode or "let" not in request, "collated expressions outside this profile")
    for option in ("allowDiskUse", "returnKey", "showRecordId"):
        require(option not in request or type(request[option]) is bool, f"boolean {option}")
    if "allowDiskUse" in request:
        rules.add("find.disk")
    if "maxTimeMS" in request:
        require(query.nat(request["maxTimeMS"]) == 0, "unbounded time only")
        rules.add("find.unbounded")

    selector = request.get("filter", {})
    if geo_near.applies(selector):
        require(not mode, "simple proximity collation")
        try:
            return geo_near.find(rows, indexes, request, rules)
        except expressions.ExpressionFailure as error:
            rules.add(str(error))
            return None
    if (fulltext.has_text(selector) or fulltext.has_score(request.get("projection"))
            or fulltext.has_score(request.get("sort"))):
        require(not mode, "text search with simple collation")
        try:
            return fulltext.find(rows, indexes, request, rules)
        except expressions.ExpressionFailure as error:
            rules.add(str(error))
            return None
    if bitwise.invalid(selector):
        rules.add("bits.reject")
        return None
    if any("partialFilterExpression" in spec for spec in indexes.values()) and "hint" not in request:
        rules.add("partial.read")
    if "let" in request:
        query.fields(selector, ["$expr"])
        bindings = request["let"]
        require(type(bindings) is dict and bindings and all(type(n) is int for n in bindings.values()),
                "integer command constants")
        scope = expressions.bindings(bindings, None, rules, {})
        rules.add("find.let")
        rows = [row for row in rows if expressions.truth(expressions.value(selector["$expr"], row, rules, scope))]
        request = {**request, "filter": {}}

    hint = request.get("hint")
    natural = False
    index = None
    if "hint" in request:
        require(type(hint) in (str, dict), "named or document hint")
        if type(hint) is dict:
            require(len(hint) == 1 and type(next(iter(hint.values()))) is int,
                    "single integer direction")
            natural = hint == {"$natural": 1}
        rules.add("find.hint")
        if not natural:
            index = hinted_keys(indexes, hint)
            if index is None:
                if any(spec.get("hidden") and hint in (spec["name"], spec["key"])
                       for spec in indexes.values()):
                    rules.add("find.hidden_hint")
                    return None
                require(hint == "absent_index", "unknown hint outside missing-index example")
                rules.add("find.missing_hint")
                return None
    if "min" in request or "max" in request:
        if hint is None:
            require(selector == {}, "missing hint without a primary-key equality")
            rules.add("find.bounds_hint")
            return None
        require(index and all(type(r.get(index)) is int for r in rows), "dense integer key")
        for key in ("min", "max"):
            if key in request:
                query.fields(request[key], [index])
                require(type(request[key][index]) is int, "integer boundary")
        lower = request.get("min", {}).get(index)
        upper = request.get("max", {}).get(index)
        require(lower is None or upper is None or lower < upper, "ascending interval")
        rows = [r for r in rows if (lower is None or lower <= r[index])
                and (upper is None or r[index] < upper)]
        rules.add("find.bounds")

    selection = {k: v for k, v in request.items() if k != "projection"}
    selected = query.select(rows, selection, rules, mode)
    if "projection" in request:
        selected = projection.apply(selected, request["projection"], selection.get("filter", {}), rules, mode)
        if selected is None:
            return None
    if "returnKey" in request:
        rules.add("find.keys")
        if request["returnKey"]:
            require("projection" not in request and not request.get("showRecordId")
                    and (natural or index), "explicit index or natural scan")
            require(natural or all(type(r.get(index)) is int for r in selected), "dense integer key")
            return [{} if natural else {index: r[index]} for r in selected]
    if "showRecordId" in request:
        rules.add("find.identity")
        if request["showRecordId"]:
            require(identifiers is not None and "projection" not in request
                    and len(selected) < request.get("batchSize", 101), "single full-document batch only")
            found = []
            for row in selected:
                key = row["_id"]
                if key in identifiers:
                    identity = identifiers[key]
                else:
                    name = "record_" + str(key)
                    identifiers[key] = Ref(name)
                    identity = Bind(name, Kind.INT64, fresh=True)
                found.append({**row, "$recordId": identity})
            return found
    return selected
