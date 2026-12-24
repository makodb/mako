"""Server-to-server constants and query options on the private config shard."""

from dataclasses import replace

from . import legacy_fields, replica, sample_markers
from .placement import cursor
from .routing import WIRE
from .terms import Contains, History, Millis, Number, Step, Timestamp, fail, ok, require

SUITE = "forwarded-options"
COLL = "entries"
DOCS = [{"_id": 1, "x": 3}, {"_id": 2, "x": 7}]
NOW = Millis(1700000000123)
CLOCK = Timestamp((1699999999 << 32) + 7)
VARIABLES = {"now": "$$NOW", "ts": "$$CLUSTER_TIME", "tag": "$$label"}
VALUES = {"now": NOW, "ts": CLOCK, "tag": "fixture"}
OPTIONS = {"let": {"label": "fixture"}, "runtimeConstants": {"localNow": NOW, "clusterTime": CLOCK,
                                                            **legacy_fields.EXTRAS}}


def local(db, rule, request, expect, *, shard=True):
    op = next(iter(request))
    concerns = {}
    if shard:
        if op in ("find", "aggregate", "distinct"):
            concerns["readConcern"] = {}
        if op in ("aggregate", "update", "delete", "findAndModify"):
            concerns["writeConcern"] = {}
    return Step((*WIRE, "forward." + rule), {**request, **concerns, "$db": db}, expect, on_member=shard)


def begin(db):
    yield local(db, "seed", {"insert": COLL, "documents": DOCS}, ok(n=2), shard=False)
    yield sample_markers.internal_client()


def read(db, rows):
    return local(db, "final", {"find": COLL, "sort": {"_id": 1}}, cursor(rows, db + "." + COLL), shard=False)


def runtime(op):
    require(op in ("aggregate", "find", "update", "findAndModify", "delete"), "variable consumer")
    db = "forward_vars_" + op.lower()
    steps = list(begin(db))
    ns = db + "." + COLL
    final = DOCS
    if op == "aggregate":
        cmd = {"aggregate": COLL, "pipeline": [{"$sort": {"_id": 1}}, {"$project": VARIABLES}],
               "cursor": {}, "fromMongos": True}
        steps.append(local(db, "missing", {**cmd, **OPTIONS, "let": {}}, fail(17276)))
        expected = cursor([{"_id": i, **VALUES} for i in (1, 2)], ns)
    elif op == "find":
        cmd = {"find": COLL, "filter": {"_id": 2}, "projection": VARIABLES}
        expected = cursor([{"_id": 2, **VALUES}], ns)
    elif op == "delete":
        match = {"_id": 1, "$expr": {"$and": [{"$eq": [var, VALUES[k]]} for k, var in VARIABLES.items()]}}
        cmd = {"delete": COLL, "deletes": [{"q": match, "limit": 1}]}
        expected = ok(n=1)
        final = DOCS[1:]
    else:
        final = [{**DOCS[0], **VALUES}, DOCS[1]]
        key = {"_id": 1}
        change = [{"$set": VARIABLES}]
        if op == "update":
            cmd = {"update": COLL, "updates": [{"q": key, "u": change}]}
            expected = ok(n=1, nModified=1)
        else:
            cmd = {"findAndModify": COLL, "query": key, "update": change, "new": True}
            expected = ok(value=final[0], lastErrorObject=Contains({"n": Number(1, True), "updatedExisting": True}))
    steps.append(local(db, "variables", {**cmd, **OPTIONS}, expected))
    steps.append(read(db, final))
    return History(db, tuple(steps), replica.ROUTER)


def settings(op, *, db=None):
    require(op in ("find", "aggregate", "distinct"), "read with shard settings")
    db = db or "forward_planner_" + op
    ns = {"db": db, "coll": COLL}
    hint = {"ns": ns, "allowedIndexes": [{"$natural": 1}]}
    options = {"indexHints": [hint], "queryFramework": "classic", "reject": False,
               "comment": {"name": "private-settings"}}
    pred = {"x": 7}
    cmds = {"find": {"find": COLL, "filter": pred},
            "aggregate": {"aggregate": COLL, "pipeline": [{"$match": pred}], "cursor": {}, "fromMongos": True},
            "distinct": {"distinct": COLL, "key": "x", "query": pred}}
    base = cmds[op]
    results = ok(values=[7]) if op == "distinct" else cursor(DOCS[1:], db + "." + COLL)
    steps = list(begin(db))
    steps.append(local(db, "settings", {**base, "querySettings": options}, results))
    if op != "distinct":
        invalid = {**base, "hint": "absent_index"}
        steps.append(local(db, "precedence", {**invalid, "querySettings": options}, results))
        steps.append(local(db, "precedence", invalid, fail(2)))
    steps.append(read(db, DOCS))
    return History(db, tuple(steps), replica.ROUTER)


def field_types(plan):
    """Preserve the private member socket and both concern documents."""
    from . import declared_booleans, declared_catalog
    from .option_pairs import malformed
    steps = []
    for step in plan.steps:
        if "forward.variables" in step.rules:
            bad = declared_catalog.rejected(step, "runtimeConstants", "declaration.constants")
            steps.append(replace(bad, on_member=True))
            for key, value in legacy_fields.WRONG.items():
                cmd = malformed(step.request, "runtimeConstants." + key, value)
                steps.append(Step((*WIRE, "legacy.constant_type"), cmd, fail(14), on_member=True))
            if step.command in ("update", "delete", "findAndModify"):
                steps.append(read(step.request["$db"], DOCS))
        if "forward.settings" in step.rules:
            rule = "declaration.forward_settings"
            for path in ("querySettings", "querySettings.queryFramework", "querySettings.indexHints"):
                bad = declared_catalog.rejected(step, path, rule)
                steps.append(replace(bad, on_member=True))
            for bad in declared_booleans.errors(step, "querySettings.reject", rule=rule):
                steps.append(replace(bad, on_member=True))
        steps.append(step)
    return replace(plan, steps=tuple(steps))


def histories():
    for op in ("aggregate", "find", "update", "findAndModify", "delete"):
        yield field_types(runtime(op))
    for op in ("aggregate", "find", "distinct"):
        yield field_types(settings(op))
