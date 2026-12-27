"""A computed image belongs to the documented side of a single modification."""

from dataclasses import replace

from . import operator_trials
from .atomic_client import AtomicClient
from .model import Model
from .terms import require


NAME = "computed_modified_image"
RULE = "atomic.computed"
CLIENT = "client.atomic_computed"


def projection():
    return {"_id": 0, "key": "$_id", "original": "$score",
            "score": {"$add": ["$score", "$$offset"]},
            "trace": ["$score", "$$offset", "$absent"],
            "level": {"$cond": [{"$gt": ["$score", 5]}, "upper", "$$REMOVE"]}}


def operations():
    inc = {"$inc": {"score": 2}}
    collision = {"doc": 1, "doc.copy": {"$add": ["$score", "$$offset"]}}
    yield {"query": {"_id": 1}, "update": inc, "fields": collision}
    yield {"query": {"_id": 1}, "update": inc}
    yield {"query": {"_id": 1}, "update": inc, "new": True}
    yield {"query": {"_id": 2}, "update": {"score": 1}}
    yield {"query": {"_id": 2}, "update": {"score": 12}, "new": True}
    yield {"query": {"_id": 2}, "remove": True}
    yield {"query": {"_id": 2}, "remove": True}
    yield {"query": {"_id": 3}, "update": {"$set": {"score": 3}}, "upsert": True}
    yield {"query": {"_id": 4}, "update": {"$set": {"score": 4}}, "upsert": True, "new": True}
    yield {"query": {"_id": 4}, "update": [{"$set": {"score": {"$add": ["$score", "$$offset"]}}}],
           "new": True}


def collision_error():
    error = operator_trials.failure(None)
    return replace(error, absent=(*error.absent, "value"))


def modify(client, cmd):
    options = {"filter": cmd["query"], "projection": cmd["fields"], "let": cmd["let"]}
    if "remove" in cmd:
        method = "findOneAndDelete"
    else:
        update = cmd["update"]
        replacement = type(update) is dict and not any(k.startswith("$") for k in update)
        method = "findOneAndReplace" if replacement else "findOneAndUpdate"
        options["replacement" if replacement else "update"] = update
        if "upsert" in cmd:
            options["upsert"] = True
        if cmd.get("new"):
            options["returnDocument"] = "After"
    return client.modify(method, options)


def history(*, driver):
    model = AtomicClient(NAME) if driver else Model(NAME, NAME)
    rows = [{"_id": 1, "score": 3, "doc": {}}, {"_id": 2, "score": 8}]
    if driver:
        model.insert(rows, many=True)
    else:
        model.issue({"insert": NAME, "documents": rows})
    for index, options in enumerate(operations()):
        request = {"fields": projection(), "let": {"offset": 10 + index}, **options}
        if driver:
            s = modify(model, request)
            expected = s.expect
            if not index:
                require(not expected.fields["success"], "conflict before making a change")
                event, = expected.fields["events"]
                expected = operator_trials.server_failure(collision_error(), event)
            model.calls[-1] = replace(s, rules=(*s.rules, CLIENT), expect=expected)
            model.find({}, sort={"_id": 1})
        else:
            model.issue({"findAndModify": NAME, **request})
            s = model.steps[-1]
            require(("projection.parent" in s.rules) == (not index), "only the initial path collision")
            expected = s.expect if index else collision_error()
            model.steps[-1] = replace(s, rules=(*s.rules, RULE), expect=expected)
            model.issue({"find": NAME, "sort": {"_id": 1}})
    return model.finish()


def histories():
    yield history(driver=False)


def clients():
    yield history(driver=True)
