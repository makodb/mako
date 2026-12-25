"""Array projections distinguish a matched position from an independent predicate."""

from dataclasses import replace

from . import operator_trials
from .atomic_client import AtomicClient
from .model import Model
from .terms import require


RULE = "atomic.array_image"
ERROR = "atomic.position_after"
CLIENT = "client.atomic_array"


def examples():
    yield "values", [1, 2, 3], {"a": 2}
    yield "path", [{"v": 1}, {"v": 2}, {"v": 3}], {"a.v": 2}
    yield "element", [{"v": 1}, {"v": 2}, {"v": 3}], {"a": {"$elemMatch": {"v": 2}}}


def requests(selector):
    fields = {"a.$": 1, "version": 1}
    change = {"query": selector, "fields": fields, "update": {"$inc": {"version": 1}}}
    yield {**change, "new": True}
    yield change
    yield {"query": selector, "fields": fields, "remove": True}


def element_requests():
    field = {"a": {"$elemMatch": {"x": 1}}}
    for _ in range(2):
        yield {"query": {"_id": 1}, "fields": field, "update": {"$pop": {"a": -1}}, "new": True}
    yield {"query": {"_id": 1}, "fields": field, "remove": True}


def rejected():
    response = operator_trials.failure(None)
    return replace(response, absent=(*response.absent, "value"))


def history(suffix, row, operations, *, driver):
    name = "array_image_" + suffix
    model = AtomicClient(name) if driver else Model(name, name)
    if driver:
        model.insert([row], many=True)
    else:
        model.issue({"insert": name, "documents": [row]})
    for request in operations:
        reject = bool(request.get("new") and "a.$" in request["fields"])
        if driver:
            args = {"filter": request["query"], "projection": request["fields"]}
            if request.get("new"):
                args["returnDocument"] = "After"
            if "update" in request:
                call = model.modify("findOneAndUpdate", {**args, "update": request["update"]})
            else:
                call = model.modify("findOneAndDelete", args)
            expected = call.expect
            require(expected.fields["success"] is not reject, "position on the new image")
            if reject:
                event, = expected.fields["events"]
                expected = operator_trials.server_failure(rejected(), event)
            model.calls[-1] = replace(call, rules=(*call.rules, CLIENT), expect=expected)
            model.find({}, sort={"_id": 1})
        else:
            model.issue({"findAndModify": name, **request})
            step = model.steps[-1]
            require((ERROR in step.rules) == reject, "position on the new image")
            rules = step.rules if reject else (*step.rules, RULE)
            model.steps[-1] = replace(step, rules=rules, expect=rejected() if reject else step.expect)
            model.issue({"find": name, "sort": {"_id": 1}})
    return model.finish()


def cases(*, driver):
    for suffix, values, selector in examples():
        row = {"_id": 42, "a": values, "version": 0}
        yield history(suffix, row, requests(selector), driver=driver)
    row = {"_id": 1, "a": [{"x": 1, "y": 1}, {"x": 1, "y": 2}]}
    yield history("pop", row, element_requests(), driver=driver)


def histories():
    yield from cases(driver=False)


def clients():
    yield from cases(driver=True)
