"""Release find fields which omit an empty document or explicit null."""

from dataclasses import replace

from .client import ComparedCall
from .operator_trials import WIRE, failure, server_failure
from .option_pairs import monitored
from .placement import cursor
from .terms import Bag, History, SourceReview, Step, fail, ok


SUITE = "declaration-find-documents"
PREFIX = "typed_find_doc_"
RULE = "declaration.find_document"
ABSENT = "declaration.find_omission"
OPTIONS = "$queryOptions"
STRICT = "declaration.find_legacy_strict"
MANUAL = "declaration.find_manual"
DRIVER = "client.find_strict_document"
ROWS = [{"_id": 1, "k": "foo"}, {"_id": 2, "k": "FOO"}]
TYPED = {
    "filter": ({"_id": 2}, ROWS[1:]),
    "sort": ({"_id": -1}, ROWS[::-1]),
    "projection": ({"_id": 1}, [{"_id": 1}, {"_id": 2}]),
    "min": ({"_id": 2}, ROWS[1:]),
    "max": ({"_id": 2}, ROWS[:1]),
    "collation": ({"locale": "en", "strength": 2}, ROWS),
}


def history(path, *, driver):
    label = PREFIX + path.lstrip("$")
    db = label.lower() + ("_c" if driver else "_w")
    ns = db + ".docs"
    seed = {"insert": "docs", "documents": ROWS, "$db": db}
    steps = [Step((*WIRE, "insert.batch"), seed, ok(n=2))]
    base = {"find": "docs", "$db": db}
    original = ROWS
    if path != "sort":
        base["sort"] = {"_id": 1}
    else:
        original = Bag(ROWS)
    if path in ("min", "max"):
        base["hint"] = "_id_"
    if path == "collation":
        base["filter"] = {"k": "foo"}
        original = ROWS[:1]
    same = cursor(original, ns)
    bad = {**base, path: "string"}
    steps.append(Step((*WIRE, RULE), bad, failure(None), invalid_type=None if path == OPTIONS else path))
    for request in (base, {**base, path: {}}, {**base, path: None}):
        review = None
        if path in request and request[path] is None:
            review = SourceReview(STRICT if path == OPTIONS else MANUAL, fail(14))
        steps.append(Step((*WIRE, ABSENT), request, same, review=review))
    if path in TYPED:
        value, rows = TYPED[path]
        steps.append(Step((*WIRE, RULE), {**base, path: value}, cursor(rows, ns)))
    steps.append(Step((*WIRE, RULE), {"find": "docs", "sort": {"_id": 1}, "$db": db}, cursor(ROWS, ns)))
    plan = History(label, tuple(steps))
    if not driver:
        return plan
    client = monitored(plan, "client.find_documents")
    calls = list(client.steps)
    for i, step in enumerate(plan.steps):
        if step.review:
            call = calls[i]
            event, = call.expect.fields["events"]
            strict = server_failure(failure(14), event)
            calls[i] = ComparedCall.alongside(call, DRIVER, strict)
    return replace(client, steps=tuple(calls))


def histories(*, driver):
    for path in (*TYPED, OPTIONS):
        yield history(path, driver=driver)
