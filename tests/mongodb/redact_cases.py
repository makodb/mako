"""Compare root/current expression scope and pruning at every document level."""
from itertools import product

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline


DATABASE = "redact_probe"
DOCUMENTS = [
    {"_id": 1, "level": 1, "child": {"level": 2, "secret": True},
     "items": [3, {"level": 2}, [{"level": 4}, []], {"level": 1}, None, [], {}]},
    {"_id": 2, "level": 2, "child": {"level": 1, "secret": False}},
    {"_id": 3, "level": 3, "items": [{"level": 2}, {"level": 2}], "empty": {}},
    {"_id": 4, "child": {"secret": True, "level": 1}, "items": [[{"level": 2}]]},
]


def redact(expression):
    return {"$redact": expression}


def cases():
    remove_two = {"$cond": [{"$eq": ["$level", 2]}, "$$PRUNE", "$$DESCEND"]}
    rules = [
        "$$KEEP", "$$DESCEND", "$$PRUNE", remove_two,
        {"$cond": [{"$eq": ["$$ROOT.level", "$$CURRENT.level"]}, "$$DESCEND", "$$PRUNE"]},
        {"$cond": [{"$gt": ["$level", 1]}, "$$KEEP", "$$DESCEND"]},
        {"$cond": ["$secret", "$$PRUNE", "$$DESCEND"]},
        {"$switch": {"branches": [
            {"case": {"$eq": ["$level", 3]}, "then": "$$KEEP"},
            {"case": {"$eq": ["$level", 2]}, "then": "$$PRUNE"}], "default": "$$DESCEND"}},
        {"$let": {"vars": {"lvl": "$level"}, "in": {"$cond": [
            {"$eq": ["$$lvl", 2]}, "$$PRUNE", "$$DESCEND"]}}},
        {"$literal": "keep"}, "prune", "descend",
    ]
    tails = [[], [{"$sort": {"_id": -1}}, {"$limit": 2}], [{"$count": "n"}]]
    for (i, rule), (j, tail), batch in product(enumerate(rules), enumerate(tails), (0, 1, 101)):
        yield f"rule-{i}-{j}-{batch}", aggregate([redact(rule), *tail], batch), []
    for i, rule in enumerate([True, None, 0, 1.25, "$missing", "hello", [], {}, "$$ROOT",
                              {"$literal": "$$KEEP"}, {"$notreal": 1}, "$$INVALID", {"$divide": [1, 0]},
                              {"$cond": [{"$eq": ["$level", 2]}, "wrong", "$$DESCEND"]},
                              {"$cond": [{"$eq": ["$_id", 2]}, 7, "$$KEEP"]}]):
        for batch in (0, 1, 101):
            yield f"validation-{i}-{batch}", aggregate([redact(rule)], batch), []

    stage = redact(remove_two)
    for name, pipeline in [
        ("facet", [{"$facet": {"safe": [stage], "all": [{"$count": "n"}]}}]),
        ("lookup", [{"$lookup": {"from": "left", "as": "safe", "let": {"max": "$level"},
                                 "pipeline": [redact({"$cond": [{"$gt": ["$level", "$$max"]},
                                                                 "$$PRUNE", "$$DESCEND"]})]}}]),
        ("union", [{"$unionWith": {"coll": "left", "pipeline": [stage]}}]),
        ("unwind", [stage, {"$unwind": "$items"}]),
        ("current-reset", [stage, {"$project": {"registered": "$$CURRENT.level"}}]),
        ("scope", [stage, {"$set": {"visible": "$$KEEP"}}]),
        ("sequential", [stage, redact({"$cond": ["$secret", "$$PRUNE", "$$DESCEND"]})]),
        ("match", [stage, {"$match": {"items.level": 2}}]),
        ("project", [stage, {"$project": {"items": 1}}]),
        ("empty", [{"$match": {"_id": 0}}, redact(123)]),
        ("early-limit", [redact({"$cond": [{"$eq": ["$_id", 2]}, 7, "$$KEEP"]}), {"$limit": 1}]),
    ]:
        yield name, aggregate(pipeline, 1), []
    yield "stable", aggregate([stage], 1, apiVersion="1", apiStrict=True), []
    yield "let", aggregate([redact({"$cond": [{"$eq": ["$level", "$$limit"]}, "$$PRUNE", "$$DESCEND"]})],
                           1, let={"limit": 2}), []
    yield "documents", aggregate([{"$documents": DOCUMENTS}, stage], 1, 1), []


def capture(address, client):
    setup = [{"dropDatabase": 1}, {"insert": "left", "documents": DOCUMENTS}]
    return capture_pipeline(address, client, DATABASE, setup, cases())


def redact_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
