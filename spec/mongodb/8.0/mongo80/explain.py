"""Unsharded explain. Each inner command executes only on a private model copy."""

from copy import deepcopy
from dataclasses import replace

from .client import Client
from .histories import read_all, seed
from .model import Model
from .stable import STRICT, error
from .terms import Contains, Elements, IfPresent, Kind, Number, OneOf, SourceReview, Step, fail, ok, require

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
    yield from aggregate_histories()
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


def timed():
    """CRUD prose 14, issued through generic C command entry points."""
    from . import bulk_counts
    from .client import Call, ClientHistory

    db, coll = "explain-test", "collection"
    setup = bulk_counts.command("client.explain_target", db, {"create": coll}, ok())
    inner = {"find": coll, "filter": {"name": "john doe"}}
    opts = {"maxTimeMS": 2000}
    body = {"explain": inner}
    sent = {"name": "explain", "database": db, "command": Contains({**body, **opts})}
    expected = Contains({"success": True, "events": [sent], "reply": reply(db + "." + coll, None, Number(0, True))},
                        ("error",))
    calls = [setup]
    for owner in ("client", "database", "collection"):
        for suffix in ("command_simple", "command_with_opts", "read_command_with_opts"):
            if suffix != "command_simple" and (owner == "client" or
                                               owner == "database" and suffix.startswith("read_")):
                continue
            api = "mongoc_" + owner + "_" + suffix
            request = {"api": api, "database": db}
            if owner == "collection" or suffix.endswith("_opts"):
                request["collection"] = coll
            if suffix == "command_simple":
                request["command"] = {**body, **opts}
            else:
                request.update(command=body, opts=opts)
            calls.append(Call(("client.explain_time", "client.monitor"), "explain", request, expected))
    return ClientHistory("driver-timed_explain", tuple(calls))


def registered_timed(plan):
    from . import stable_client
    from .terms import same_pattern
    expected, = stable_client.ordinary([timed()])
    return same_pattern(plan, expected)


def clients():
    yield from aggregate_clients()
    yield timed()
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


def pipeline_reply(namespace, mode, returned, *, terminal=None):
    """The optimizer chooses how much work belongs in the query plan."""
    direct, staged = [], []
    # The boolean aggregate option does not select an explicit verbosity.
    if mode == "inline":
        options = (ok(queryPlanner=planner(namespace, Elements(Kind.DOCUMENT))),)
    else:
        plan = reply(namespace, mode, returned)
        options = plan.choices if type(plan) is OneOf else (plan,)
    for plan in options:
        fields = dict(plan.fields)
        del fields["ok"]
        base = fields["queryPlanner"]
        nested = Contains(fields, (*plan.absent, "stages", "cursor"))
        cursor_stage = Contains({"$cursor": nested})
        stages = [cursor_stage, terminal] if terminal else Elements(Kind.DOCUMENT, 1, first=cursor_stage)
        staged.append(Contains({"ok": Number(1), "stages": stages},
                               ("queryPlanner", "cursor", "executionStats", "writeErrors", "writeConcernError")))
        if terminal:
            continue
        fields = {**fields, "queryPlanner": Contains({**base.fields, "optimizedPipeline": True})}
        direct.append(Contains({"ok": Number(1), **fields}, (*plan.absent, "stages", "cursor")))
    choices = tuple(direct + staged)
    return choices[0] if len(choices) == 1 else OneOf(choices)


def aggregate_step(model, mode, *, unwind=False, output=False, merge=False):
    require(mode in (*MODES, "inline"), "known aggregation explanation")
    require(not model.state.live and model.state.data, "seeded collection")
    stages = [{"$match": {"v": {"$gte": 30}}}]
    if unwind:
        # The unwind leaves this scalar-only input's cardinality unchanged.
        require(all(type(row.get("v")) is int for row in model.state.data.values()), "scalar unwind")
        stages.append({"$unwind": "$v"})
    inner = {"aggregate": model.collection, "pipeline": stages, "cursor": {}}
    trial = deepcopy(model)
    require(trial.issue(inner) is None, "single-batch pipeline")
    rows = trial.steps[-1].expect.fields["cursor"].fields["firstBatch"]
    size = len(rows) if type(rows) is list else len(rows.members)
    terminal = review = None
    if output or merge:
        require(output != merge and model.collection != "sink" and not unwind and mode != "inline", "isolated output")
        dest = {"db": model.database, "coll": "sink"}
        if output:
            stages.append({"$out": "sink"})
            terminal = Contains({"$out": Contains(dest)})
        else:
            modes = {"whenMatched": "replace", "whenNotMatched": "insert"}
            stages.append({"$merge": {"into": "sink", "on": "_id", **modes}})
            terminal = Contains({"$merge": Contains({"into": Contains(dest), "on": "_id", **modes})})
    if mode == "inline":
        inner.pop("cursor")
        request = {**inner, "explain": True}
        rules = ["aggregate.explain"]
    else:
        request = {"explain": inner}
        if mode is not None:
            request["verbosity"] = mode
        rules = ["explain.aggregate"]
        if merge:
            rules.append("explain.merge")
        if output:
            rules.append("explain.writing")
            if mode != "queryPlanner":
                review = SourceReview("explain.output", fail())
    result = pipeline_reply(model.database + "." + model.collection, mode, Number(size, True), terminal=terminal)
    return Step((*WIRE, *rules), {**request, "$db": model.database}, result, review=review)


def aggregate_histories():
    m = seeded("pipeline")
    for unwind in (False, True):
        for mode in ("inline", *MODES):
            m.steps.append(aggregate_step(m, mode, unwind=unwind))
    query = {"aggregate": m.collection, "pipeline": [{"$sort": {"_id": 1}}], "cursor": {}}
    m.issue(query)
    plain = m.steps.pop()
    m.steps.append(replace(plain, request={**plain.request, "explain": False},
                           rules=(*plain.rules, "aggregate.normal")))
    for enabled in (True, False):
        request = {**query, "explain": enabled, **STRICT, "$db": m.database}
        m.steps.append(Step((*WIRE, "aggregate.strict_explain"), request, error("api.strict")))
    read_all(m)
    yield m.finish()

    for mode in MODES:
        m = seeded("pipeline_output_" + (mode or "default"))
        m.steps.append(aggregate_step(m, mode, output=True))
        m.issue({"listCollections": 1, "nameOnly": True, "filter": {"name": "sink"}})
        read_all(m)
        yield m.finish()
        for op in ("merge", "output"):
            m = seeded("existing_" + op + "_" + (mode or "default"))
            other = Model("destination", "sink", m.database)
            other.issue({"insert": "sink", "documents": [{"_id": 3, "prior": True}, {"_id": 9}]})
            read_all(other)
            m.steps.append(other.steps[0])
            m.steps.append(aggregate_step(m, mode, **{op: True}))
            m.steps.append(other.steps[1])
            read_all(m)
            yield m.finish()


def aggregate_clients():
    c = Client("explain_pipeline")
    c.insert(seed(), many=True)
    m = Model("driver_pipeline", c.collection)
    m.state.data = deepcopy(c.data)
    for mode in ("inline", "queryPlanner", "executionStats"):
        step = aggregate_step(m, mode)
        command = dict(step.request)
        command.pop("$db")
        c.call("command_simple", {"command": command, "collectionReadConcern": "majority"},
               ("client.explain_aggregate",), [command], absent=("readConcern", "writeConcern", "$readPreference"),
               reply=step.expect)
    c.find({}, sort={"_id": 1})
    yield c.finish()
