"""Bounded reciprocal rank fusion with exact common-denominator scores."""

from math import isfinite, lcm

from .expressions import ExpressionFailure
from .predicate import NUMBERS
from .query import fields, simple
from .terms import Kind, require


SCORE = {"$round": [{"$meta": "score"}, 8]}
DETAILS = {"$meta": "scoreDetails"}
PLAIN = {"$match", "$sort", "$skip", "$limit"}


def compute(rows, rankings, weights):
    require(len(rows) <= 100 and len(rankings) <= 8, "bounded fusion")
    by_id = {r["_id"]: r for r in rows}
    require(len(by_id) == len(rows) and all(type(k) is int for k in by_id), "unique integer identifiers")
    factor = lcm(*range(61, 61 + len(rows)))
    scores = {}
    for name, documents in rankings.items():
        weight = weights.get(name, 1)
        require(type(weight) in NUMBERS and isfinite(weight) and 0 <= weight <= 16
                and int(weight * 2) == weight * 2, "nonnegative half-unit weights")
        for rank, doc in enumerate(documents, 1):
            key = doc["_id"]
            require(doc == by_id.get(key), "unmodified input document")
            scores[key] = scores.get(key, 0) + int(weight * 2) * (factor // (60 + rank))
    return [(by_id[k], scores[k], factor * 2) for k in sorted(scores, key=scores.get, reverse=True)]


def rounded(n, d):
    scaled, r = divmod(n * 100_000_000, d)
    require(abs(2 * r - d) * 100_000 > d, "away from a floating rounding boundary")
    return (scaled + (r * 2 > d)) / 100_000_000


def validate(branches, weights):
    require(type(branches) is dict and type(weights) is dict, "named branches and weights")
    if not branches:
        raise ExpressionFailure("fusion.count")
    for name, stages in branches.items():
        if not name or name.startswith("$") or "." in name:
            raise ExpressionFailure("fusion.names")
        simple(name)
        require(type(stages) is list and all(type(s) is dict and len(s) == 1 for s in stages),
                "one operator per stage")
        ops = [next(iter(s)) for s in stages]
        if set(ops) & {"$project", "$set", "$group"}:
            raise ExpressionFailure("fusion.selection")
        require(set(ops) <= PLAIN, "local selection stages")
        if "$sort" not in ops:
            raise ExpressionFailure("fusion.rank")
    require(weights.keys() <= branches.keys(), "weights refer to existing branches")
    for weight in weights.values():
        require(type(weight) in NUMBERS, "numeric weight")
        if weight < 0:
            raise ExpressionFailure("fusion.weight")


def apply(rows, stages, rules, run):
    fields(stages[0], ["$rankFusion"])
    spec = stages[0]["$rankFusion"]
    fields(spec, ["input"], ["combination", "scoreDetails"])
    fields(spec["input"], ["pipelines"])
    branches = spec["input"]["pipelines"]
    combination = spec.get("combination", {})
    fields(combination, [], ["weights"])
    weights = combination.get("weights", {})
    validate(branches, weights)
    require(type(spec.get("scoreDetails", False)) is bool, "boolean scoreDetails")
    rules.add("fusion.stage")
    if weights:
        rules.add("fusion.weighted")
    ranks = {name: run(rows, branch, rules) for name, branch in branches.items()}
    require(all(type(v) is list for v in ranks.values()), "ordered branch results")
    ranked = compute(rows, ranks, weights)
    require(all((a[1] - b[1]) * 10**10 > a[2] for a, b in zip(ranked, ranked[1:])),
            "indeterminate fused rank tie")
    if spec.get("scoreDetails"):
        rules.add("fusion.details")
    score = False
    detail = None
    for stage in stages[1:]:
        if "$limit" in stage:
            fields(stage, ["$limit"])
            require(type(stage["$limit"]) is int and stage["$limit"] > 0, "positive limit")
            ranked = ranked[:stage["$limit"]]
            rules.add("stage.limit")
        else:
            fields(stage, ["$addFields"])
            extra = stage["$addFields"]
            fields(extra, [], ["rrf", "explanation"])
            if "rrf" in extra:
                require(extra["rrf"] == SCORE and not score, "one rounded score")
                score = True
                rules.add("fusion.score")
            if "explanation" in extra:
                require(extra["explanation"] == DETAILS and not detail and spec.get("scoreDetails"),
                        "explicit score details")
                detail = Kind.DOCUMENT
                rules.add("fusion.metadata")
    result = []
    for row, numerator, denominator in ranked:
        require(not {"rrf", "explanation"}.intersection(row), "fresh output fields")
        item = row.copy()
        if score:
            item["rrf"] = rounded(numerator, denominator)
        if detail:
            item["explanation"] = detail
        result.append(item)
    return result
