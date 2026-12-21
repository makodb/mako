"""Published update pipelines and client-side model validation with readback."""

from dataclasses import replace

from . import bulk_handles, collection_bulk
from .atomic_client import AtomicClient
from .client import Client, example_call
from .terms import Contains, Kind, require


PIPELINES = "updateWithPipelines"
REJECTIONS = ("updateOne-validation", "updateMany-validation", "replaceOne-validation",
              "bulkWrite-update-validation", "client-bulkWrite-update-validation")


def tag(call, rule):
    return replace(call, rules=(*call.rules, rule))


def pipeline(item, method):
    args = item["arguments"]
    if method == "bulkWrite":
        request, = args["requests"]
        (name, model), = request.items()
        require(name in ("updateOne", "updateMany") and type(model["update"]) is list, "one pipeline request")
        plan, = collection_bulk.programs(item)
        steps = tuple(tag(s, "client.pipeline_program") if s.request["api"] == collection_bulk.PREFIX + "execute"
                      else s for s in plan.steps)
        return replace(plan, steps=steps)
    require(method in ("findOneAndUpdate", "updateOne", "updateMany") and type(args["update"]) is list,
            "published update pipeline")
    c = AtomicClient("pipeline_" + str(item["testIndex"]))
    c.insert(item["documents"], many=True)
    if method == "findOneAndUpdate":
        c.modify(method, args)
    else:
        example_call(c, method, args)
    c.calls[-1] = tag(c.calls[-1], "client.pipeline_program")
    c.find({}, sort={"_id": 1})
    return c.finish()


def rejection(item, method):
    args = item["arguments"]
    if method in ("bulkWrite", "clientBulkWrite"):
        field = "requests" if method == "bulkWrite" else "models"
        require(set(args) == {field}, "one model with default options")
        model, = args[field]
        (action, opts), = model.items()
    else:
        action, opts = method, args
    require(action in ("replaceOne", "updateOne", "updateMany"), "known update action")
    key = "replacement" if action == "replaceOne" else "update"
    value, selector = opts[key], opts["filter"]
    require(set(opts) == {"filter", key} and type(selector) is dict and type(value) is dict and value
            and next(iter(value)).startswith("$") == (key == "replacement"), "invalid first field required")
    c = Client("reject_" + method + "_" + str(item["testIndex"]))
    if method == "bulkWrite":
        batch = collection_bulk.CollectionBulk(c.name, local=True)
        c.collection = batch.collection
    c.insert(item["documents"], many=True)
    if method == "bulkWrite":
        batch.append(collection_bulk.ACTIONS[action], selector, value, {})
        require(not batch.operations, "invalid model entered collection batch")
        batch.record("destroy", "batch")
    elif method == "clientBulkWrite":
        batch = bulk_handles.Bulk(c.name)
        batch.append(action, "contract." + c.collection, query=selector, value=value)
        require(not batch.models, "invalid model entered client batch")
        batch.record("opts_destroy", "setting")
        batch.record("_destroy", "handle")
    else:
        error = Contains({"domain": "command", "invalidArgument": True, "message": Kind.NONEMPTY})
        c.call(collection_bulk.ACTIONS[action], {"filter": selector, "update": value},
               ("client.invalid", "client.reject_program"), [], local_command="update",
               success=False, error=error)
    if method in ("bulkWrite", "clientBulkWrite"):
        for call in batch.calls:
            rejected = {"client.collection_bad_form", "client.bulk_bad_model"}.intersection(call.rules)
            c.calls.append(tag(call, "client.reject_program") if rejected else call)
    c.find({}, sort={"_id": 1})
    return c.finish()


def published(item):
    require(set(item) == {"suite", "testIndex", "documents", "method", "arguments"}, "update program inputs only")
    method = item["method"]
    vector = {k: v for k, v in item.items() if k != "method"}
    if item["suite"] == PIPELINES:
        return pipeline(vector, method)
    require(item["suite"] in REJECTIONS, "reviewed rejection suite")
    return rejection(vector, method)


def histories(vectors):
    for item in vectors:
        yield published(item)
