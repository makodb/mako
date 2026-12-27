"""Nonretryable findAndModify with the text scores from the published two searches."""

from dataclasses import replace

from .atomic_client import AtomicClient
from .fulltext import SCORE
from .model import Model
from .terms import require


RULE = "atomic.text_score"
CLIENT = "client.atomic_text"


def requests(order):
    search = "one two" if order else "four"
    options = {"query": {"$text": {"$search": search}}}
    metadata = {"score": SCORE}
    if order:
        options["sort"] = metadata
    initial = [{"$set": {"addedField": 1}}]
    increment = [{"$set": {"addedField": {"$add": ["$addedField", 1]}}}]
    if order:
        yield {**options, "update": initial}
        yield {**options, "update": increment, "new": True}
    options["fields"] = metadata
    yield {**options, "update": increment if order else initial}
    yield {**options, "update": increment, "new": True}
    yield {**options, "remove": True}


def modify(client, request):
    args = {"filter": request["query"]}
    if "fields" in request:
        args["projection"] = request["fields"]
    if "sort" in request:
        args["sort"] = request["sort"]
    if request.get("new"):
        args["returnDocument"] = "After"
    if "remove" in request:
        call = client.modify("findOneAndDelete", args)
    else:
        call = client.modify("findOneAndUpdate", {**args, "update": request["update"]})
    require(call.expect.fields["success"], "successful text search and image")
    client.calls[-1] = replace(call, rules=(*call.rules, CLIENT))


def history(order, *, driver):
    name = "text_image_" + ("order" if order else "score")
    model = AtomicClient(name) if driver else Model(name, name, "catalog_" + name)
    rows = [{"_id": i, "numbers": text} for i, text in enumerate(("one", "two", "one two", "four"), 1)]
    index = {"createIndexes": model.collection, "indexes": [{"name": "numbers_text", "key": {"numbers": "text"}}]}
    if driver:
        model.insert(rows, many=True)
        model.setup(index)
    else:
        model.issue({"insert": name, "documents": rows})
        model.issue(index)
    for request in requests(order):
        if driver:
            modify(model, request)
            model.find({}, sort={"_id": 1})
        else:
            model.issue({"findAndModify": name, **request})
            require(RULE in model.steps[-1].rules, "text selection and image")
            model.issue({"find": name, "sort": {"_id": 1}})
    return model.finish()


def histories():
    for order in (False, True):
        yield history(order, driver=False)


def clients():
    for order in (False, True):
        yield history(order, driver=True)
