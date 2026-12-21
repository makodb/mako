"""Finite mapReduce relation on two private namespaces.

Interpret only fixed, pure arithmetic functions. Emissions are grouped by
small integer key. Summation is invariant under partition and permutation.
"""

from dataclasses import replace

from . import query, scripting
from .client import simple_commands
from .output import Output
from .placement import cursor
from .terms import Bag, Code, Number, Step, Timestamp, fail, ok, require

EMIT = "function() { emit(this.g, this.v); }"
TWICE = "function() { if (this.v > 0) { emit(this.g, this.v); emit(this.g, 1); } }"
SCALE = "function() { emit(this.g, this.v * factor); }"
SUM = "function(key, values) { return values.reduce(function(a, b) { return a + b; }); }"
OFFSET = "function(key, total) { return total + extra; }"
INCREMENT = "function inc() { return emit(0, this.x + 1) }"
ADD = "function sum(key, values) { return values.reduce((acc, x) => acc + x); }"
INLINE = {"inline": 1}
WIRE = ("wire.frame", "wire.body")


def input_rows():
    return [{"_id": i, "g": key, "v": x} for i, (key, x) in
            enumerate(((1, 5), (2, 4), (1, -2), (3, 9), (2, 7)), 1)]


def totals(data, request, rules):
    mapper = scripting.source(request["map"])
    reducer = scripting.source(request["reduce"])
    require((mapper in (EMIT, TWICE, SCALE) and reducer == SUM) or (mapper, reducer) == (INCREMENT, ADD),
            "known mapper and sum reducer")
    require(len(data) <= 64, "bounded input")
    scope = request.get("scope", {})
    expected = {"factor"} if mapper == SCALE else set()
    if "finalize" in request:
        require(scripting.source(request["finalize"]) == OFFSET, "known finalizer")
        expected.add("extra")
    query.fields(scope, expected)
    factor = scripting.scalar(scope.get("factor", 1))
    extra = scripting.scalar(scope.get("extra", 0))
    if expected:
        rules.add("map.scope")
    match = query.predicate(request.get("query", {}), set())
    rows = [row for row in data if match(row)]
    if "sort" in request:
        require(request["sort"] in ({"_id": -1}, {"_id": 1}), "sort on the primary index")
        rows = query.order(rows, request["sort"], set())
    if "limit" in request:
        require("sort" in request and query.nat(request["limit"]) > 0, "ordered positive limit")
        rows = rows[:request["limit"]]
    if {"query", "sort", "limit"}.intersection(request):
        rules.add("map.select")
    output = {}
    for row in rows:
        if mapper == INCREMENT:
            rules.add("map.increment")
            output[0] = output.get(0, 0) + scripting.scalar(row["x"]) + 1
            continue
        k, v = scripting.scalar(row["g"]), scripting.scalar(row["v"])
        if mapper == TWICE and v <= 0:
            continue
        emitted = (v, 1) if mapper == TWICE else (v * factor,)
        output[k] = output.get(k, 0) + sum(emitted)
    return {k: v + extra for k, v in output.items()}


def document(key, value):
    return {"_id": Number(key), "value": Number(value)}


def command(name, output, mapper=EMIT, reducer=SUM, **options):
    return {"mapReduce": name, "map": mapper, "reduce": reducer, "out": output, **options}


def run(o, output, mapper=EMIT, reducer=SUM, **options):
    src, dst = o.source, o.destination
    require(src.state.catalog.exists and not src.state.live and not dst.state.live, "quiescent input")
    query.fields(options, [], ["query", "sort", "limit", "scope", "finalize", "verbose", "jsMode",
                               "collation", "maxTimeMS", "comment", "writeConcern", "bypassDocumentValidation"])
    for field in ("verbose", "jsMode", "bypassDocumentValidation"):
        require(type(options.get(field, False)) is bool, "boolean option")
    require(options.get("collation", {"locale": "simple"}) == {"locale": "simple"}, "simple collation")
    require(options.get("maxTimeMS", 0) == 0, "no time limit")
    cmd = {**command(src.collection, output, mapper, reducer, **options), "$db": src.database}
    rules = {*WIRE, "map.functions"}
    values = totals(src.state.data.values(), cmd, rules)
    if output == INLINE:
        require(type(output["inline"]) is int and "writeConcern" not in options, "inline selector")
        rules.add("map.inline")
        expect = ok(results=Bag([document(k, v) for k, v in values.items()]))
    else:
        require(options.get("writeConcern", {"w": 1}) == {"w": 1}, "acknowledged output")
        if type(output) is str:
            require(not dst.state.catalog.exists and src.database == dst.database
                    and output == dst.collection, "fresh output collection")
            action, result = "replace", output
        else:
            require(type(output) is dict, "named output")
            actions = output.keys() - {"db"}
            require(len(actions) == 1 and actions <= {"replace", "merge", "reduce"}, "one output action")
            action, = actions
            require(dst.state.catalog.exists or action == "replace", "existing target for merge or reduce")
            require(output[action] == dst.collection and output.get("db", src.database) == dst.database,
                    "private output namespace")
            result = dst.collection
            if "db" in output:
                result = {"db": dst.database, "collection": dst.collection}
                rules.add("map.database")
        rules.add("map." + action)
        require("finalize" not in options and not (action == "replace" and dst.state.catalog.validator),
                "simple output policy")
        old = dst.state.data
        updated = {} if action == "replace" else dict(old)
        writes = []
        for key, value in values.items():
            if action == "reduce" and key in old:
                value += old[key]["value"]
            row = {"_id": key, "value": value}
            updated[key] = row
            writes.append(row)
        bypass = options.get("bypassDocumentValidation", False)
        reject = dst.state.catalog.constraint(old, set(), bypass)
        if dst.state.catalog.validator:
            require(len(writes) == 1 and action == "merge", "one validated write")
            rules.add("map.validation")
        if any(reject(row) for row in writes):
            expect = fail()
        else:
            dst.state.catalog.exists = True
            dst.state.data, dst.state.durable = updated, False
            expect = ok(result=result)
    if "verbose" in options:
        rules.add("map.verbose")
        expect = replace(expect, absent=(*expect.absent, "timing", "timeMillis"))
    o.steps.append(Step(tuple(sorted(rules)), cmd, expect))


def observe(o, *, reopen=False):
    dst = o.destination
    o.read(dst, reopen=reopen)
    batch = [document(key, row["value"]) for key, row in sorted(dst.state.data.items())]
    step = o.steps[-1]
    o.steps[-1] = replace(step, rules=(*step.rules, "map.persisted"),
                          expect=cursor(batch, dst.database + "." + dst.collection))
    o.read(o.source)


def example(label, *, cross=False):
    o = Output("map_" + label, cross_database=cross)
    o.insert(o.source, input_rows())
    return o


def write(action, *, cross=False, recovery=False, driver=False):
    label = action + ("_other" if cross else "") + ("_restart" if recovery else "") + ("_client" if driver else "")
    o = example(label, cross=cross)
    dst = o.destination
    out = dst.collection
    if action != "fresh":
        o.insert(dst, [{"_id": 1, "value": 50}, {"_id": 9, "value": 12}])
        out = {action: dst.collection}
        if cross:
            out["db"] = dst.database
    run(o, out, Code(EMIT), Code(SUM), writeConcern={"w": 1}, bypassDocumentValidation=False)
    observe(o, reopen=recovery)
    return o.finish()


def inline(label):
    o = example(label)
    run(o, INLINE)
    run(o, INLINE, Code(TWICE), jsMode=True, verbose=True)
    run(o, INLINE, SCALE, Code(SUM), scope={"factor": 3, "extra": 4}, finalize=Code(OFFSET),
        query={"v": {"$gt": 0}}, sort={"_id": -1}, limit=3, verbose=False, jsMode=False,
        collation={"locale": "simple"}, maxTimeMS=0, comment={"tag": "scoped"})
    run(o, INLINE, query={"_id": -1})
    o.read(o.source)
    return o.finish()


def validated():
    o = example("validation")
    dst = o.destination
    o.issue(dst, {"create": dst.collection, "validator": {"value": {"$gt": 99}}})
    o.insert(dst, [{"_id": 9, "value": 100}])
    for bypass in (False, True):
        run(o, {"merge": dst.collection}, bypassDocumentValidation=bypass, query={"g": 1})
        observe(o)
    return o.finish()


def invalid(label, key, value):
    o = example("bad_" + label)
    cmd = {**command(o.source.collection, INLINE), key: value, "$db": o.source.database}
    rule = "map.causal" if key == "readConcern" else "map.types"
    o.steps.append(Step((*WIRE, rule), cmd, fail(), invalid_type=key if rule == "map.types" else None))
    o.read(o.source)
    return o.finish()


def increment():
    o = Output("map_increment")
    o.insert(o.source, [{"_id": 1, "x": 11}, {"_id": 2, "x": 22}])
    run(o, {"replace": o.destination.collection}, Code(INCREMENT), Code(ADD))
    observe(o)
    return o.finish()


def histories():
    yield increment()
    yield inline("inline")
    for action in ("fresh", "replace", "merge", "reduce"):
        yield write(action)
    yield write("merge", cross=True)
    yield validated()
    for key, source in (("map", EMIT), ("reduce", SUM), ("finalize", OFFSET)):
        yield invalid(key, key, False)
        yield invalid("scope_" + key, key, Code(source, {"extra": 1}))
    yield invalid("causal", "readConcern", {"afterClusterTime": Timestamp((1 << 32) + 1)})


def clients():
    for history in (inline("inline_client"), write("reduce", driver=True)):
        yield simple_commands(history.name, "client.map", history.steps)
