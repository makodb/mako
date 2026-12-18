"""Replayable $unionWith differential, including changes between cursor pages."""
from itertools import product

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline


DATABASE = "union_with_probe"


def union(spec):
    return {"$unionWith": spec}


def cases():
    documents = {"pipeline": [{"$documents": [{"n": 2}, {"n": 9}, {"n": 9}]}]}
    forms = [
        "right", {"coll": "right"}, {"coll": "right", "pipeline": []},
        {"coll": "right", "pipeline": [{"$match": {"n": {"$gte": 3}}}, {"$project": {"_id": 0, "n": 1}}]},
        documents, {"coll": "missing"}, {"coll": "view"},
        {"coll": "right", "pipeline": [union("left")]},
        {"coll": "right", "pipeline": [{"$limit": 1}]},
    ]
    tails = [
        [],
        [{"$group": {"_id": "$n", "count": {"$sum": 1}}}, {"$sort": {"_id": 1}}],
        [{"$match": {"n": {"$gte": 2}}}, {"$sort": {"n": 1, "side": 1}}, {"$skip": 1}, {"$limit": 3}],
    ]
    for (i, form), (j, tail), batch in product(enumerate(forms), enumerate(tails), (0, 1, 101)):
        yield f"valid-{i}-{j}-{batch}", aggregate([union(form), *tail], batch), []
    for i, operand in enumerate([
        None, True, 1, [], {}, {"coll": 1}, {"pipeline": {}}, {"coll": "right", "unknown": 1},
        {"coll": ""}, {"coll": "a\x00b"}, {"pipeline": []}, {"pipeline": [{"$match": {}}]},
        {"coll": "right", "pipeline": [{"$documents": [{"x": 1}]}]},
        {"coll": "right", "pipeline": [1]}, {"coll": "right", "pipeline": [{}]},
        {"coll": "right", "pipeline": [{"$out": "output"}]},
        {"coll": "right", "pipeline": [{"$merge": "output"}]},
        {"coll": None}, {"pipeline": None}, ".abc", "a.b", "a$b",
        {"coll": "right", "pipeline": [{"$unknown": 1}]},
        {"coll": "right", "pipeline": [{"$currentOp": {}}]},
    ]):
        yield f"validation-{i}", aggregate([union(operand)]), []

    right = union("right")
    for name, pipeline in [
        ("two", [right, union(documents)]),
        ("early-limit", [union(""), {"$limit": 1}]),
        ("prefix-limit", [{"$limit": 1}, right]),
        ("suffix-limit", [right, {"$limit": 4}]),
        ("empty-left", [{"$match": {"n": 42}}, right]),
        ("left-count", [{"$count": "n"}, right]),
        ("right-count", [union({"coll": "view", "pipeline": [{"$count": "n"}]})]),
        ("prefix-sort", [{"$sort": {"n": -1}}, right]),
        ("suffix-unwind", [right, {"$set": {"a": [1, 2]}}, {"$unwind": "$a"}]),
        ("facet", [{"$facet": {"both": [right], "local": [{"$count": "n"}]}}]),
        ("nested-facet", [{"$facet": {"both": [union({"coll": "right", "pipeline": [{"$facet": {"a": []}}]})]}}]),
        ("facet-documents", [{"$facet": {"both": [union(documents)]}}]),
        ("lookup", [{"$lookup": {"from": "missing", "let": {"k": "$n"}, "as": "rows", "pipeline": [
            union({"coll": "right", "pipeline": [{"$match": {"$expr": {"$eq": ["$n", "$$k"]}}}]})]}}]),
        ("branch-lookup", [union({"coll": "view", "pipeline": [
            {"$lookup": {"from": "left", "localField": "n", "foreignField": "n", "as": "rows"}}]})]),
        ("lookup-first", [{"$lookup": {"from": "right", "localField": "n", "foreignField": "n", "as": "rows"}}, right]),
        ("lookup-filtered-union", [{"$lookup": {"from": "right", "localField": "n", "foreignField": "n", "as": "rows"}},
                                   union({"coll": "right", "pipeline": [{"$limit": 1}]})]),
        ("lookup-union-documents", [{"$lookup": {"from": "right", "localField": "n", "foreignField": "n", "as": "rows"}},
                                    union(documents)]),
        ("union-first", [right, {"$lookup": {"from": "right", "localField": "n", "foreignField": "n", "as": "rows"}}]),
        ("fold-error", [union({"coll": "right", "pipeline": [{"$set": {"a": {"$divide": [1, 0]}}}]}), {"$limit": 1}]),
        ("late-error", [union("")]),
        ("skip-branch", [right, {"$skip": 4}]),
    ]:
        yield name, aggregate(pipeline, 1), []
    yield "no-left", aggregate([right], 1, "missing"), []
    yield "view-source", aggregate([right], 1, "view"), []
    yield "collectionless", aggregate([{"$documents": [{"n": 2}]}, right], 1, 1), []
    yield "variables", aggregate([union({"coll": "right", "pipeline": [
        {"$match": {"$expr": {"$gte": ["$n", "$$threshold"]}}}]})], 1, let={"threshold": 3}), []
    yield "stable", aggregate([right], 1, apiVersion="1", apiStrict=True), []
    for depth in (20, 21):
        stages = []
        for _ in range(depth):
            stages = [union({"coll": "missing", "pipeline": stages})]
        yield f"depth-{depth}", aggregate(stages, 0), []
    for batch in (2, 3, 4):
        yield f"replace-{batch}", aggregate([union(f"tmp{batch}")], batch), [
            {"drop": f"tmp{batch}"}, {"insert": f"tmp{batch}", "documents": [{"_id": 9}]}]


def capture(address, client):
    setup = [
        {"dropDatabase": 1},
        {"insert": "left", "documents": [{"_id": n, "n": n, "side": "left"} for n in range(3)]},
        {"insert": "right", "documents": [{"_id": n, "n": n, "side": "right"} for n in range(2, 5)]},
        {"create": "view", "viewOn": "right", "pipeline": [{"$match": {"n": {"$gte": 3}}}]},
        *[{"insert": f"tmp{batch}", "documents": [{"_id": i} for i in (20, 21, 22)]} for batch in (2, 3, 4)],
    ]
    return capture_pipeline(address, client, DATABASE, setup, cases())


def union_with(addresses, client):
    return compare_pipeline(addresses, client, capture)
