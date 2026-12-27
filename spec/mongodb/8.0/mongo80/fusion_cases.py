"""One collection, independent selections and reciprocal rank weights."""

from dataclasses import replace

from .aggregate_cases import run
from .client import Client
from .fusion import DETAILS, SCORE
from .terms import Contains, Kind, Step, fail, ok


PROFILE = "rank-fusion"
FLAGS = ("featureFlagRankFusionBasic", "featureFlagRankFusionFull")


def arguments():
    return [word for name in FLAGS for word in ("--setParameter", name + "=true")]


def settings(enabled):
    request = {"getParameter": 1, **dict.fromkeys(FLAGS, 1), "featureCompatibilityVersion": 1, "$db": "admin"}
    expected = {name: Contains({"value": enabled}) for name in FLAGS}
    return Step(("wire.frame", "wire.body", "fusion.flags"), request,
                ok(featureCompatibilityVersion=Contains({"version": "8.0"}), **expected))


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
        h = run("fusion_" + name, data(), [stages])
        yield replace(h, profile=PROFILE, steps=(settings(True), *h.steps))
        control = run("fusion_off_" + name, data(), [stages])
        setup, command, read = control.steps
        blocked = replace(command, rules=("wire.frame", "wire.body", "fusion.off"), expect=fail(224))
        yield replace(control, steps=(settings(False), setup, blocked, read))
    h = run("fusion_invalid", data(), [
        [fuse({})], [fuse(branches(), {"first": -1})],
        *([fuse({name: branches()["first"]})] for name in ("", "$bad", "bad.name")),
        [fuse({"ordinary": [{"$match": {"choice": 2}}]})],
        [fuse({"rewrite": [*branches()["first"], {"$set": {"value": 1}}]})],
        [fuse({"project": [*branches()["second"], {"$project": {"choice": 1}}]})]])
    yield replace(h, profile=PROFILE, steps=(settings(True), *h.steps))


def clients():
    for name, stages in (("rank", [fuse(branches())]),
                         ("rank_scores", [fuse(subset(), {"first": 2}), *scores()])):
        c = Client("fusion_" + name)
        c.insert(data(), many=True)
        c.aggregate(stages, batchSize=2)
        c.find({}, sort={"_id": 1})
        yield replace(c.finish(), profile=PROFILE)
        disabled = Client("fusion_off_" + name)
        disabled.insert(data(), many=True)
        command = {"aggregate": disabled.collection, "cursor": {"batchSize": 2}, "pipeline": stages}
        error = Contains({"domain": "server", "code": 224, "message": Kind.NONEMPTY})
        disabled.call("aggregate", {"pipeline": stages, "opts": {"batchSize": 2}}, ("client.fusion_off",),
                      [command], absent=("batchSize",), success=False, error=error, errorReply=fail(224), rows=[])
        disabled.find({}, sort={"_id": 1})
        yield disabled.finish()
