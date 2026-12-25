"""Sampling a view before and after replacing the view's pipeline."""

from dataclasses import replace

from .client import ComparedCall, simple_commands
from .sampling_cases import draw, even, samples
from .terms import SampleExecution, SourceReview, ViewScan, ok
from .views import Views


CASES = (("omitted", None), ("empty", []), ("identity", [{"$match": {}}]))


def observe(v, *, identity):
    aggregate = {"aggregate": "draw", "pipeline": [draw(7)], "cursor": {}}
    target = v.db + ".base"
    v.describe("draw")
    v.step({"explain": aggregate, "verbosity": "queryPlanner"},
           ok(stages=ViewScan(target)), "sample.view_scan")
    if identity:
        other = SourceReview("sample.view_inline", ok(stages=SampleExecution(target, True)))
        v.steps[-1] = replace(v.steps[-1], review=other)
    v.read(aggregate)


def history(path, name, pipeline):
    v = Views(f"sample_{path}_{name}")
    v.issue("base", {"insert": "base", "documents": samples(400)})
    v.define("draw", "base", pipeline)
    observe(v, identity=True)
    v.define("draw", "base", [even()], modify=True)
    observe(v, identity=False)
    v.issue("base", {"find": "base", "sort": {"_id": 1}, "batchSize": 401})
    return v.finish()


def histories():
    for case in CASES:
        yield history("wire", *case)


def clients():
    for case in CASES:
        h = history("c", *case)
        client = simple_commands(h.name, "client.view_samples", (replace(s, review=None) for s in h.steps))
        calls = []
        for step, call in zip(h.steps, client.steps, strict=True):
            if step.command == "explain":
                call = replace(call, rules=(*call.rules, "client.sample_view_scan"))
                if step.review:
                    reply = replace(call.expect, fields={**call.expect.fields, "reply": step.review.expect})
                    call = ComparedCall.alongside(call, "client.sample_view_inline", reply)
            calls.append(call)
        yield replace(client, steps=tuple(calls))
