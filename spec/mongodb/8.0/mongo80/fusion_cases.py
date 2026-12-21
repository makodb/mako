"""One collection, independent selections and reciprocal rank weights."""

from .aggregate_cases import run
from .client import Client
from .fusion import DETAILS, SCORE


def data():
    return [{"_id": i, "priority": i, "choice": j} for i, j in enumerate([1, 5, 2, 3, 4], 1)]


def branches():
    return {"first": [{"$sort": {"priority": 1}}], "second": [{"$sort": {"choice": 1}}]}


def fuse(inputs, weights=None, details=False):
    spec = {"input": {"pipelines": inputs}}
    if weights is not None:
        spec["combination"] = {"weights": weights}
    if details:
        spec["scoreDetails"] = True
    return {"$rankFusion": spec}


def subset():
    return {"first": [{"$match": {"priority": {"$lte": 3}}}, {"$sort": {"priority": 1}}],
            "second": [{"$sort": {"choice": 1}}, {"$skip": 1}, {"$limit": 3}]}


def scores():
    return [{"$addFields": {"rrf": SCORE}}]


def histories():
    for name, stages in (
            ("default", [fuse(branches())]),
            ("single", [fuse({"first": branches()["first"]})]),
            ("weight", [fuse(branches(), {"first": 0.5, "second": 3}), {"$limit": 3}]),
            ("zero", [fuse(branches(), {"second": 0})]),
            ("union", [fuse(subset(), {"first": 2})]),
            ("scores", [fuse(subset(), {"first": 2}), *scores()]),
            ("details", [fuse(branches(), details=True)]),
            ("metadata", [fuse(branches(), details=True), {"$addFields": {"explanation": DETAILS}}])):
        yield run("fusion_" + name, data(), [stages])
    yield run("fusion_invalid", data(), [
        [fuse({})], [fuse(branches(), {"first": -1})],
        *([fuse({name: branches()["first"]})] for name in ("", "$bad", "bad.name")),
        [fuse({"ordinary": [{"$match": {"choice": 2}}]})],
        [fuse({"rewrite": [*branches()["first"], {"$set": {"value": 1}}]})],
        [fuse({"project": [*branches()["second"], {"$project": {"choice": 1}}]})]])


def clients():
    for name, stages in (("rank", [fuse(branches())]),
                         ("rank_scores", [fuse(subset(), {"first": 2}), *scores()])):
        c = Client("fusion_" + name)
        c.insert(data(), many=True)
        c.aggregate(stages, batchSize=2)
        c.find({}, sort={"_id": 1})
        yield c.finish()
