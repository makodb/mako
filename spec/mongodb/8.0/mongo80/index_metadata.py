"""Debugging metadata from the published unsharded index and scan plans."""

from dataclasses import replace

from .client import Call, ClientHistory
from .model import Model
from .operator_trials import WIRE, simple_command
from .placement import cursor
from .terms import Contains, Number, OrderedDocument, Step, ok, require


RULE = "project.index_key"
BUILD = "project.compound_index"
CLIENT = "client.project_index"
INDEX = {"a": 1, "b": 1}


def examples():
    yield {"_id": 0, "a": 1}, False
    yield {"_id": 0, "a": 0}, False
    yield {"_id": 1}, False
    yield {"_id": 0}, False
    yield {}, False
    yield {"_id": 1}, True


def image(row, selection, *, aggregate, indexed):
    if "a" in selection:
        result = {"a": row["a"]} if selection["a"] else {"b": row["b"]}
    elif selection.get("_id") or aggregate:
        result = {"_id": row["_id"]} if selection.get("_id", 1) else {}
    else:
        result = {k: v for k, v in row.items() if k != "_id" or "_id" not in selection}
    if indexed:
        result["c"] = OrderedDocument({k: row[k] for k in INDEX})
    return result


def operations(model, rows, *, indexed):
    hint = INDEX if indexed else {}
    for selection, ordered in examples():
        match = {} if ordered else {"a": {"$gt": 20}}
        projected = {**selection, "c": {"$meta": "indexKey"}}
        sort = {"a": 1}
        selected = sorted(rows, key=lambda row: row["a"]) if ordered else [r for r in rows if r["a"] > 20]
        require(ordered or len(selected) == 1, "one unsorted result")
        query = {"find": model.collection, "filter": match, "projection": projected}
        pipeline = [{"$match": match}, {"$project": projected}]
        if ordered:
            query["sort"] = sort
            pipeline.insert(0, {"$sort": sort})
        command = {"aggregate": model.collection, "pipeline": pipeline, "cursor": {}}
        for request in (query, command):
            expected = [image(r, selection, aggregate="aggregate" in request, indexed=indexed) for r in selected]
            yield Step((*WIRE, RULE), {**request, "hint": hint, "$db": model.database},
                       cursor(expected, model.database + "." + model.collection))


def history(indexed, *, driver):
    suffix = "compound" if indexed else "scan"
    name = "index_key_" + suffix
    collection = ("c_" if driver else "w_") + name
    model = Model(name, collection, "catalog_" + collection)
    rows = [{"_id": i, "a": i * 10, "b": value} for i, value in enumerate("xyz", 1)]
    model.issue({"insert": collection, "documents": rows})
    if indexed:
        build = {"createIndexes": collection, "indexes": [{"name": "a_1_b_1", "key": INDEX}],
                 "$db": model.database}
        model.steps.append(Step((*WIRE, BUILD), build,
                                ok(numIndexesBefore=Number(1, True), numIndexesAfter=Number(2, True))))
    model.steps.extend(operations(model, rows, indexed=indexed))
    model.issue({"find": collection, "sort": {"_id": 1}})
    return model.finish()


def histories():
    for indexed in (True, False):
        yield history(indexed, driver=False)


def clients():
    for indexed in (True, False):
        plan = history(indexed, driver=True)
        calls = []
        for step in plan.steps:
            request, event = simple_command(step, plan.profile)
            if indexed and step.command == "createIndexes":
                spec, = step.request["indexes"]
                changes = {"indexes": [{**spec, "key": OrderedDocument(INDEX)}]}
            elif indexed and RULE in step.rules:
                changes = {"hint": OrderedDocument(INDEX)}
            else:
                changes = {}
            command = event["command"]
            event = {**event, "command": replace(command, fields={**command.fields, **changes})}
            expect = Contains({"events": [event], "success": True, "reply": step.expect}, ("error",))
            calls.append(Call(("client.monitor", CLIENT), step.command, request, expect))
        yield ClientHistory("driver-" + plan.name, tuple(calls))
