"""Isolated map-reduce argument, function, result and catalog predicates."""

from dataclasses import replace

from . import map_reduce as mr
from .client import ComparedCall
from .operator_trials import failure, server_failure, simple_command
from .option_pairs import monitored, rejection
from .terms import Code, SourceReview, Step, require


SUITE = "map-option-types"
INLINE = ("map", "reduce", "out", "query", "sort", "limit", "finalize", "scope", "jsMode",
          "verbose", "collation", "maxTimeMS")
STORED = ("bypassDocumentValidation", "writeConcern")
INVALID = {"out": {"inline": 1, "notinline": 0},
           "map": Code("function() { emit(this.g); }"),
           "reduce": Code("function(k, a) { return a.missing.field; }")}


def inline(o):
    mr.run(o, mr.INLINE, Code(mr.SCALE), Code(mr.SUM), query={"v": {"$gt": 0}},
           sort={"_id": -1}, limit=3, scope={"factor": 3, "extra": 4}, finalize=Code(mr.OFFSET),
           jsMode=True, verbose=True, collation={"locale": "simple"}, maxTimeMS=0, comment={"case": "map"})


def history(path, *, driver):
    require(path in (*INLINE, *STORED, "grammar", "null"), "fixed map-reduce control")
    o = mr.example(("c_" if driver else "w_") + path)
    if path in STORED:
        dst = o.destination
        o.insert(dst, [{"_id": 1, "value": 50}, {"_id": 9, "value": 12}])
        # Ask the model for the pre-write observations before a successful
        # merge changes D. These checks must precede the valid control.
        mr.observe(o)
        before = o.steps[-2:]
        del o.steps[-2:]
        mr.run(o, {"merge": dst.collection}, bypassDocumentValidation=True, writeConcern={"w": 1})
        control = o.steps.pop()
        o.steps.append(rejection(mr.WIRE, control.request, path, "option.map_type"))
        o.steps.extend((*before, control))
        mr.observe(o)
    elif path == "null":
        mr.run(o, mr.INLINE)
        absent = o.steps[-1]
        command = {**absent.request, "finalize": None}
        o.steps.append(Step((*absent.rules, "map.null"), command, absent.expect,
                            review=SourceReview("map.finalizer", failure(None))))
        o.read(o.source)
    else:
        inline(o)
        control = o.steps.pop()
        req = control.request
        if path == "grammar":
            for key in ("map", "reduce", "out"):
                missing = {k: v for k, v in req.items() if k != key}
                o.steps.append(Step((*mr.WIRE, "map.required"), missing, failure(None)))
            o.steps.append(Step((*mr.WIRE, "map.required"), {**req, "alloy": "extra"}, failure(None)))
        else:
            o.steps.append(rejection(mr.WIRE, req, path, "option.map_type"))
            if path in INVALID:
                rule = "map.extra_out" if path == "out" else "map.execution"
                o.steps.append(Step((*mr.WIRE, rule), {**req, path: INVALID[path]}, failure(None)))
        o.steps.append(control)
        o.read(o.source)
    return replace(o.finish(), name="map_type_" + path)


def client(plan):
    result = monitored(plan, "client.map_pair")
    if plan.name != "map_type_null":
        return result
    calls = list(result.steps)
    step = plan.steps[2]
    _, event = simple_command(step, plan.profile)
    call = replace(calls[2], rules=(*calls[2].rules, "client.map_null"))
    calls[2] = ComparedCall.alongside(call, "client.map_finalizer", server_failure(step.review.expect, event))
    return replace(result, steps=tuple(calls))


def independent(plan, index):
    name = plan.name.removeprefix("driver-").removeprefix("map_type_")
    return index > (2 if name in STORED else 1)


def histories(*, driver):
    for path in (*INLINE, *STORED, "grammar", "null"):
        plan = history(path, driver=driver)
        yield client(plan) if driver else plan
