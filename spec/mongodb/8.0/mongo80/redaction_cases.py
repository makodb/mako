"""Structural exclusions, opaque subtrees and locally evaluated tag sets."""

from .aggregate_cases import run
from .client import Client


def tree():
    return [{"_id": 1, "level": 1, "limit": 2, "header": "ok",
             "internal": {"level": 5, "child": {"level": 1}},
             "list": [0, None, {"level": 5}, {"level": 2, "n": 1}, {"level": 0, "hidden": {"level": 5}}],
             "other": {"level": 1, "leaf": {"level": 3}, "n": 5}},
            {"_id": 2, "level": 5, "limit": 3, "child": {"level": 0}},
            {"_id": 3, "level": 0, "limit": 4, "child": {"level": 5}},
            {"_id": 4, "level": 2, "limit": 2, "list": [{"level": 3}, {"level": 5}]}]


def tags():
    return [{"_id": 1, "tags": ["x", "y"], "parts": [{"tags": ["y"], "v": 0}, {"tags": ["z"], "v": 1}]},
            {"_id": 2, "tags": ["x"], "parts": [{"tags": ["y"], "v": 2}]},
            {"_id": 3, "tags": ["y"], "parts": [{"tags": ["z"]}, {"tags": ["x", "y"]}]}]


def gate():
    return {"$cond": [{"$gt": ["$$CURRENT.level", "$$ROOT.limit"]}, "$$PRUNE",
                      {"$cond": [{"$eq": ["$level", 0]}, "$$KEEP", "$$DESCEND"]}]}


def visible(labels):
    size = {"$size": {"$setIntersection": ["$tags", labels]}}
    return {"$cond": {"if": {"$gt": [size, 0]}, "then": "$$DESCEND", "else": "$$PRUNE"}}


def stage(test):
    return [{"$redact": test}, {"$sort": {"_id": 1}}]


def histories():
    yield run("redact_controls", tree(), [stage("$$" + action) for action in ("KEEP", "PRUNE", "DESCEND")])
    yield run("redact_levels", tree(), [stage(gate()),
              stage({"$cond": [{"$eq": ["$level", 5]}, "$$PRUNE", "$$DESCEND"]})])
    yield run("redact_labels", tags(), [stage(visible(roles)) for roles in (["y"], ["z"], ["x", "y"])])
    yield run("redact_invalid", tree(), [stage(action) for action in (1, None, True, "$level")])
    yield run("redact_unreached", tree(), [stage({"$cond": [{"$gte": ["$_id", 1]}, v, 77]})
              for v in ("$$PRUNE", "$$KEEP")])


def clients():
    c = Client("redact_gate")
    c.insert(tree(), many=True)
    c.aggregate(stage(gate()), batchSize=2)
    c.find({}, sort={"_id": 1})
    yield c.finish()
    c = Client("redact_tags")
    c.insert(tags(), many=True)
    c.aggregate(stage(visible("$$labels")), let={"labels": ["y"]})
    yield c.finish()
