"""Controlled rank fusion grammar with a real, tie-free ranked selection."""

from dataclasses import replace

from . import fusion_cases as fusion
from .operator_trials import Subject, population, reject


OPERATOR = "$rankFusion"


def invalid():
    branches = fusion.branches()
    valid = fusion.fuse(branches)[OPERATOR]
    one = branches["first"]
    yield "argument", "not_an_object", "document", 9
    yield "missing", {}, "document", 40414
    yield "unknown", {"unknown": "bad field"}, "document", 40415
    yield "pipelines", {"input": {}}, "document", 40414
    yield "spec", {"input": {"pipelines": "not an object"}}, "document", 14
    yield "empty", {"input": {"pipelines": {}}}, "document", 2
    yield "input_extra", {"input": {"pipelines": branches, "unknown": True}}, "input", 40415
    for key, code in (("", 15998), ("$bad", 16410), ("bad.name", 16412)):
        yield "name_" + str(code), {"input": {"pipelines": {key: one}}}, "names", code
    for label, stages, code in (
            ("array", {"$sort": {"priority": 1}}, 14), ("empty_branch", [], 9834300),
            ("rank", [{"$match": {"choice": 2}}], 9191100),
            ("nested", [fusion.fuse(branches)], 10473002),
            ("projection", [*one, {"$project": {"priority": 1}}], 9191103)):
        yield label, {"input": {"pipelines": {"first": stages}}}, "input", code
    for label, option, code in (
            ("combination", "wrong", 14), ("combination_extra", {"unknown": True}, 40415),
            ("weights", {"weights": "wrong"}, 14)):
        yield label, {**valid, "combination": option}, "combination", code
    for label, weights, code in (
            ("negative", {"first": -1}, 9460300), ("numeric", {"first": "one"}, 13118),
            ("misnamed", {"first": 2, "other": 1}, 9967500),
            ("extra", {"first": 2, "second": 1, "other": 1}, 9460301)):
        yield label, {**valid, "combination": {"weights": weights}}, "weights", code


def embed(collection, path, stage):
    pipeline = [stage]
    for name in reversed(path):
        if name == "lookup":
            pipeline = [{"$lookup": {"from": collection, "as": "docs", "pipeline": pipeline}}]
        else:
            pipeline = [{"$unionWith": {"coll": collection, "pipeline": pipeline}}]
    return pipeline


def cases(*, driver):
    stages = fusion.branches()
    control = fusion.fuse(stages, {"first": 0.5, "second": 3})
    errors = [(label, [{OPERATOR: spec}], rule, code) for label, spec, rule, code in invalid()]
    parents = ("lookup", "unionWith")
    for outer in parents:
        for path in ((outer,), *((outer, child) for child in parents)):
            errors.append(("_".join(path), path, "position", 11178500))

    for condition, bad, rule, code in errors:
        target = Subject("pipeline", OPERATOR, condition)
        m = population(target, fusion.data(), driver=driver)
        m.issue({"aggregate": m.collection, "pipeline": [control], "cursor": {}})
        if rule == "position":
            bad = embed(m.collection, bad, fusion.fuse(stages))
        invalid_cmd = {"aggregate": m.collection, "pipeline": bad, "cursor": {}, "$db": m.database}
        plan = reject(m, target, invalid_cmd, ("limits.fusion_" + rule,), code)
        yield replace(plan, profile=fusion.PROFILE, steps=(plan.steps[0], fusion.settings(True), *plan.steps[1:]))
