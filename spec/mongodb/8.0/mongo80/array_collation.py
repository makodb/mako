"""Array positions and order under inherited or explicit English collation."""

from dataclasses import replace

from .collated_sets import ENGLISH
from .image_collation import prepare


CLIENT = "client.array_collation"


def inputs():
    return [
        {"_id": 0, "str": "a", "array": [{"str": v} for v in ("b", "A", "B", "a")]},
        {"_id": 1, "str": "a", "elemMatch": [{"str": "A"}, "ignored"]},
        {"_id": 2, "str": "A", "elemMatch": ["ignored", {"str": "a"}]},
        {"_id": 3, "str": "B"},
    ]


def operations():
    text = {"str": "A"}
    selected = {**text, "elemMatch": {"$elemMatch": {"str": "a"}}}
    positional = {"_id": 1, "elemMatch.$": 1}
    sorted_array = {"sortedArray": {"$sortArray": {"input": "$array", "sortBy": {"str": 1}}}}
    yield "find", selected, positional, {}
    yield "find", text, sorted_array, {}
    for remove in (False, True):
        change = {"remove": True} if remove else {"update": {"$set": {"updated": True}}}
        yield "findAndModify", {"_id": 1, **selected}, {**positional, "updated": 1}, change
        yield "findAndModify", {"_id": 0, **text}, {"_id": 1, "str": 1, **sorted_array}, (
            change if remove else {**change, "new": True})


def execute(client, command, query, projection, change, opts):
    if command == "find":
        client.find(query, sort={"_id": 1}, projection=projection, **opts)
        call = client.calls[-1]
    else:
        args = {"filter": query, "projection": projection, **opts}
        if "remove" in change:
            call = client.modify("findOneAndDelete", args)
        else:
            if change.get("new"):
                args["returnDocument"] = "After"
            call = client.modify("findOneAndUpdate", {**args, "update": change["update"]})
    client.calls[-1] = replace(call, rules=(*call.rules, CLIENT))


def history(name, default, mode, *, driver):
    model = prepare("array_collation_" + name, default, inputs(), driver=driver)
    opts = {"collation": mode} if mode else {}
    for command, query, projection, change in operations():
        if driver:
            execute(model, command, query, projection, change, opts)
        elif command == "find":
            model.issue({"find": model.collection, "filter": query, "projection": projection, "sort": {"_id": 1},
                         **opts})
        else:
            model.issue({"findAndModify": model.collection, "query": query, "fields": projection, **change, **opts})
        if command == "findAndModify":
            if driver:
                model.find({}, sort={"_id": 1})
            else:
                model.issue({"find": model.collection, "sort": {"_id": 1}})
    return model.finish()


def cases(*, driver):
    yield history("explicit", None, ENGLISH, driver=driver)
    yield history("override", {**ENGLISH, "strength": 3}, ENGLISH, driver=driver)
    yield history("inherit", ENGLISH, None, driver=driver)


def histories():
    yield from cases(driver=False)


def clients():
    yield from cases(driver=True)
