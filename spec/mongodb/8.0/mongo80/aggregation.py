"""Pipeline composition with explicit order and cardinality constraints."""

from .accumulators import group
from .query import nat, order, predicate, project, simple
from .terms import Bag, require


def options(opts):
    require(not set(opts) - {"hint", "maxTimeMS", "comment", "allowDiskUse", "batchSize"},
            "unmodeled aggregate option")
    require(type(opts.get("allowDiskUse", False)) is bool, "boolean disk use")
    require(nat(opts.get("maxTimeMS", 0)) == 0, "no finite time limits in this profile")
    require(opts.get("hint", "_id_") in ("_id_", {"_id": 1}), "only the primary index")
    if "batchSize" in opts:
        require(nat(opts["batchSize"]) > 0, "positive client batch size")


def pipeline(rows, stages, rules):
    require(type(stages) is list, "pipeline must be an array")
    ordered = False
    for stage in stages:
        require(type(stage) is dict and len(stage) == 1, "one stage per document")
        name, arg = next(iter(stage.items()))
        if name == "$match":
            match = predicate(arg, rules)
            rows = [row for row in rows if match(row)]
        elif name == "$sort":
            rows = order(rows, arg, rules)
            ordered = True
        elif name == "$project":
            rows = project(rows, arg, rules)
        elif name == "$group":
            rows = group(rows, arg, ordered, rules)
            ordered = False
        elif name == "$count":
            simple(arg)
            rows = [{arg: len(rows)}] if rows else []
        elif name == "$sortByCount":
            rows = group(rows, {"_id": arg, "count": {"$sum": 1}}, ordered, rules)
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
