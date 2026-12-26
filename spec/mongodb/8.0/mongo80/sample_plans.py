"""Explain the same fixed-size selection that the client then executes."""

from dataclasses import replace

from .client import Call, Client, ComparedCall
from .operator_trials import simple_command
from .sampling_cases import draw
from .terms import Contains, SampleExecution, SourceReview, Step, ok
from .transactions import Transactions


PREFIX = "plan_sample_"
CASES = (
    # Record threshold, draw threshold, preceding filter, release examples.
    (100, 4, False), (101, 4, False), (1000, 30, False),
    (1000, 49, False), (1000, 50, False), (1000, 51, False), (1000, 60, False),
    (1000, 30, True), (1000, 50, True), (100, 5, False), (120, 6, False),
)


def inputs(n, size, first_match):
    name = f"{PREFIX}{n}_{size}" + ("_match" if first_match else "")
    rows = [{"_id": i, "a": i} for i in range(n)]
    stages = [draw(size), {"$match": {"a": {"$gte": 0}}}]
    if first_match:
        stages.reverse()
    return name, rows, stages


def explanation(collection, stages, count):
    # Express the strict 5 percent cutoff by integer comparison.
    eligible = ("$sample" in stages[0] and count > 100
                and 20 * stages[0]["$sample"]["size"] < count)
    body = {"aggregate": collection, "pipeline": stages, "cursor": {}}
    command = {"explain": body, "verbosity": "queryPlanner", "$db": "contract"}
    expect = ok(stages=SampleExecution("contract." + collection, eligible))
    rule = "sample.random_plan" if eligible else "sample.scan_plan"
    other = None
    if "$sample" in stages[0] and count > 100 and 20 * stages[0]["$sample"]["size"] == count:
        other = SourceReview("sample.cutoff_equal", ok(stages=SampleExecution("contract." + collection, True)))
    return Step(("wire.frame", "wire.body", rule), command, expect, review=other)


def with_plan_review(call, step):
    if step.review is None:
        return call
    result = replace(call.expect, fields={**call.expect.fields, "reply": step.review.expect})
    return ComparedCall.alongside(call, "client.sample_" + step.review.rule.removeprefix("sample."), result)


def replica(n, size, first_match):
    name, rows, stages = inputs(n, size, first_match)
    t = Transactions(name)
    t.issue({"insert": name, "documents": rows})
    t.steps.append(explanation(name, stages, n))
    session = t.session()
    t.begin(session)
    t.issue({"aggregate": name, "pipeline": stages, "cursor": {}}, session)
    t.end(session, False)
    t.issue({"find": name, "sort": {"_id": 1}, "batchSize": 1024})
    return t.finish()


def monitored(n, size, first_match):
    name, rows, stages = inputs(n, size, first_match)
    c = Client(name)
    c.insert(rows, many=True)
    step = explanation(c.collection, stages, n)
    req, started = simple_command(step, "standalone")
    result = Contains({"events": [started], "success": True, "reply": step.expect}, ("error",))
    call = Call(("client.monitor", "client.sample_plan"), "explain", req, result)
    c.calls.append(with_plan_review(call, step))
    c.aggregate(stages)
    c.find({}, sort={"_id": 1}, batchSize=1024)
    return c.finish()


def histories():
    for case in CASES:
        yield replica(*case)


def clients():
    for case in CASES:
        yield monitored(*case)
