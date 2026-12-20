"""Unsharded explain. Each inner command executes only on a private model copy."""

from copy import deepcopy
from dataclasses import replace

from .client import Client
from .histories import read_all, seed
from .model import Model
from .stable import STRICT
from .terms import Contains, Elements, IfPresent, Kind, Number, OneOf, Step, fail, ok, require

MODES = ("queryPlanner", "executionStats", "allPlansExecution", None)
CHANGES = ("update", "delete", "findAndModify")
WIRE = ("wire.frame", "wire.body")


def planner(ns, rejected):
    # Classic and slot-based plans put the root stage in different places.
    tree = OneOf((Contains({"stage": Kind.NONEMPTY}, ("queryPlan",)),
                  Contains({"queryPlan": Contains({"stage": Kind.NONEMPTY})})))
    return Contains({"namespace": ns, "winningPlan": tree, "rejectedPlans": rejected})


def reply(namespace, mode, returned):
    require(mode in MODES, "documented verbosity")
    any_plan = planner(namespace, Elements(Kind.DOCUMENT))
    if mode == "queryPlanner":
        result = ok(queryPlanner=any_plan)
        return replace(result, absent=(*result.absent, "executionStats"))
    stats = {"executionSuccess": IfPresent(True), "nReturned": returned,
             "executionTimeMillis": Kind.NONNEGATIVE, "totalKeysExamined": Kind.NONNEGATIVE,
             "totalDocsExamined": Kind.NONNEGATIVE, "executionStages": Contains({"stage": Kind.NONEMPTY})}
    if mode == "executionStats":
        return ok(queryPlanner=any_plan, executionStats=Contains(stats, ("allPlansExecution",)))
    # Without competition the array may be omitted or empty. With competing
    # plans the partial execution information must be present.
    partial = Elements(Kind.DOCUMENT)
    return OneOf((
        ok(queryPlanner=planner(namespace, []),
           executionStats=Contains({**stats, "allPlansExecution": IfPresent(partial)})),
        ok(queryPlanner=planner(namespace, Elements(Kind.DOCUMENT, 1)),
           executionStats=Contains({**stats, "allPlansExecution": Elements(Kind.DOCUMENT, 1)})),
    ))


def explain(model, inner, mode=None, *, strict=False, comment=None):
    require(type(inner) is dict and inner, "a command to explain")
    name = next(iter(inner))
    require(name in ("find", "distinct", "count", *CHANGES), "supported explanation")
    if name in ("update", "delete"):
        ops = inner.get(name + "s")
        require(type(ops) is list and len(ops) == 1, "one write statement")
    require(not model.state.live and model.state.data, "a seeded, idle namespace")
    trial = deepcopy(model)
    require(trial.issue(inner) is None, "inner cursor cannot span batches")
    predicted = trial.steps[-1].expect
    require(type(predicted) is Contains and predicted.fields.get("ok") == Number(1)
            and "writeErrors" not in predicted.fields, "successful inner command")
    request = {"explain": deepcopy(inner)}
    if mode is not None:
        request["verbosity"] = mode
    if comment is not None:
        request["comment"] = deepcopy(comment)
    if strict:
        require(mode in MODES and name == "find", "strict find explanation")
        request.update(STRICT)
    request["$db"] = model.database
    if mode == "unknown":
        return Step((*WIRE, "explain.invalid"), request, fail())
    require(mode in MODES, "unmodeled verbosity")
    rules = [*WIRE, "explain.plan"]
    if mode != "queryPlanner":
        rules.append("explain.stats")
    if mode in (None, "allPlansExecution"):
        rules.append("explain.candidates")
    if strict:
        rules.append("explain.strict")
    returned = Kind.NONNEGATIVE
    if name == "find" and mode != "queryPlanner":
        rows = predicted.fields["cursor"].fields["firstBatch"]
        require(type(rows) is list, "ordered find output")
        returned = Number(len(rows), True)
        rules.append("explain.returned")
    if name in CHANGES:
        require(trial.state.data != model.state.data, "hypothetical write must change the test data")
        rules.append("explain.write")
    return Step(tuple(rules), request, reply(model.database + "." + model.collection, mode, returned))


def seeded(name):
    m = Model("explain_" + name, "items", "catalog_explain_" + name)
    m.issue({"insert": m.collection, "documents": seed()})
    return m


def writes(collection):
    yield {"update": collection, "updates": [{"q": {"group": 1}, "u": {"$inc": {"v": 1}}, "multi": True}]}
    yield {"update": collection, "updates": [{"q": {"_id": 9}, "u": {"$set": {"v": 1}}, "upsert": True}]}
    yield {"delete": collection, "deletes": [{"q": {"group": 0}, "limit": 0}]}
    yield {"findAndModify": collection, "query": {"_id": 2}, "update": {"$set": {"v": 99}}, "new": True}
    yield {"findAndModify": collection, "query": {"_id": 4}, "remove": True}


def histories():
    m = seeded("read")
    for mode in MODES:
        for inner in ({"find": "items", "filter": {"v": 30}},
                      {"find": "items", "filter": {"v": 80}},
                      {"find": "items", "filter": {"v": {"$gte": 20}}, "sort": {"_id": -1},
                       "skip": 1, "limit": 2},
                      {"count": "items", "query": {"group": 0}},
                      {"distinct": "items", "key": "group", "query": {"v": {"$lt": 35}}}):
            m.steps.append(explain(m, inner, mode, comment={"case": "read"}))
    m.steps.append(explain(m, {"find": "items", "filter": {"v": 30}}, "unknown"))
    read_all(m)
    yield m.finish()

    m = seeded("strict")
    for mode in MODES:
        m.steps.append(explain(m, {"find": "items", "filter": {"v": 20}}, mode, strict=True))
    yield m.finish()

    m = seeded("indexed")
    m.issue({"createIndexes": "items", "indexes": [
        {"key": {"group": 1}, "name": "by_group"}, {"key": {"v": 1}, "name": "by_v"}]})
    for mode in MODES:
        needle = {"find": "items", "filter": {"group": 1, "v": 30}}
        m.steps.append(explain(m, needle, mode))
    yield m.finish()

    for i, inner in enumerate(writes("items")):
        m = seeded("change_" + str(i))
        for mode in MODES:
            m.steps.append(explain(m, inner, mode))
            read_all(m)
            read = m.steps.pop()
            m.steps.append(replace(read, rules=(*read.rules, "explain.unchanged")))
        yield m.finish()


def clients():
    c = Client("explain")
    c.insert(seed(), many=True)
    m = Model("driver_explain", c.collection)
    m.state.data = deepcopy(c.data)
    for mode in MODES:
        step = explain(m, {"find": c.collection, "filter": {"v": 30}}, mode)
        command = dict(step.request)
        command.pop("$db")
        c.call("command_simple", {"command": command, "collectionReadConcern": "majority"},
               ("client.explain",), [command], absent=("readConcern", "writeConcern", "$readPreference"),
               reply=step.expect)
    c.find({}, sort={"_id": 1})
    yield c.finish()
