"""Pipeline composition with explicit order and cardinality constraints."""

from . import collation
from .accumulators import group
from .expressions import bindings, truth, value
from .query import fields, nat, order, simple
from .reshape import transform
from .terms import Bag, require


def options(opts):
    require(not set(opts) - {"hint", "maxTimeMS", "comment", "allowDiskUse", "batchSize", "let", "collation"},
            "unmodeled aggregate option")
    require(type(opts.get("allowDiskUse", False)) is bool, "boolean disk use")
    require(nat(opts.get("maxTimeMS", 0)) == 0, "no finite time limits in this profile")
    require(opts.get("hint", "_id_") in ("_id_", {"_id": 1}), "only the primary index")
    if "batchSize" in opts:
        require(nat(opts["batchSize"]) > 0, "positive client batch size")
    if "let" in opts:
        require(type(opts["let"]) is dict, "command let requires a document")


def pipeline(rows, stages, rules, let=None, mode=None):
    require(type(stages) is list, "pipeline must be an array")
    scope = {}
    if let is not None:
        rules.add("aggregate.let")
        scope = bindings(let, None, rules, {})
    ordered = False
    for stage in stages:
        require(type(stage) is dict and len(stage) == 1, "one stage per document")
        name, arg = next(iter(stage.items()))
        require(not mode or name in ("$match", "$sort", "$count") and not (type(arg) is dict and "$expr" in arg),
                "collated pipeline profile")
        if name == "$match" and type(arg) is dict and "$expr" in arg:
            fields(arg, ["$expr"])
            rules.add("stage.expression")
            rows = [row for row in rows if truth(value(arg["$expr"], row, rules, scope))]
        elif name == "$match":
            match = collation.matcher(arg, rules, mode)
            rows = [row for row in rows if match(row)]
        elif name == "$sort":
            rows = order(rows, arg, rules, mode, allow_unique=True)
            ordered = True
        elif name in ("$project", "$unset", "$set", "$addFields", "$replaceWith", "$replaceRoot"):
            rows = transform(rows, name, arg, rules, scope)
        elif name == "$group":
            rows = group(rows, arg, ordered, rules, scope)
            ordered = False
        elif name == "$count":
            simple(arg)
            rows = [{arg: len(rows)}] if rows else []
        elif name == "$sortByCount":
            rows = group(rows, {"_id": arg, "count": {"$sum": 1}}, ordered, rules, scope)
            require(len({r["count"] for r in rows}) == len(rows), "frequency ties")
            rows.sort(key=lambda row: -row["count"])
            ordered = True
        elif name in ("$skip", "$limit"):
            require(ordered or len(rows) <= 1, "unordered window")
            require(nat(arg) > 0, "window needs a positive count")
            rows = rows[arg:] if name == "$skip" else rows[:arg]
        else:
            require(False, f"unmodeled pipeline stage {name}")
        rules.add("stage." + name[1:].lower())
    return rows if ordered or len(rows) <= 1 else Bag(rows)
