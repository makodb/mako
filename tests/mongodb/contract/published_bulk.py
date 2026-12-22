"""Check unified assertions against the pure model and retain only source inputs."""

import json

from mongo80 import collection_bulk
from mongo80.client import PublishedCall
from mongo80.terms import Violation, check
from examples import applicable, implies, require_success


SUFFIXES = ("arrayFilters", "comment", "delete-hint", "deleteMany-let", "deleteOne-let",
            "replaceOne-let", "replaceOne-sort", "update-hint", "updateMany-let", "updateOne-let",
            "updateOne-sort")
COUNTS = collection_bulk.COUNTS


def compare(vector, plan, initial, test):
    execute, = (s for s in plan.steps if s.request["api"] == collection_bulk.PREFIX + "execute")
    fields = execute.expect.fields
    require_success(execute)
    name = plan.name
    group, = test["expectEvents"]
    started = [e["commandStartedEvent"] for e in group["events"] if "commandStartedEvent" in e]
    succeeded = [e["commandSucceededEvent"] for e in group["events"] if "commandSucceededEvent" in e]
    if len(started) + len(succeeded) != len(group["events"]) or not started:
        raise ValueError("unsupported collection batch events")
    for required, event in zip(started, fields["events"], strict=True):
        command = event["command"]
        kind = event["name"]
        if (set(required) - {"command", "databaseName", "commandName"}
                or required.get("commandName", kind) != kind
                or required.get("databaseName", initial["databaseName"]) != initial["databaseName"]):
            raise ValueError("incorrect published command target")
        if command.fields[kind] != execute_collection(plan):
            raise ValueError("incorrect rebinding of the model collection")
        mapped = {**command.fields, kind: initial["collectionName"]}
        implies(required["command"], mapped, name + ".started")
    checks = ["startedFields"]
    if succeeded or "succeeded" in fields:
        if ([list(e) for e in group["events"]] != [["commandStartedEvent"], ["commandSucceededEvent"]]
                or len(vector["arguments"]["requests"]) != 1 or execute.request.get("observeWriteResult") is not True
                or len(fields.get("succeeded", [])) != 1 or "client.sorted_reply" not in execute.rules):
            raise ValueError("expected one observed start and success in callback order")
        observed, = fields["succeeded"]
        if observed["name"] != fields["events"][0]["name"]:
            raise ValueError("unexpected command success name")
        implies(succeeded, [{"commandName": observed["name"], "reply": observed["reply"]}], name + ".reply")
        checks.append("replyFields")
    wanted = test["operations"][0].get("expectResult")
    if wanted is not None:
        if not COUNTS.keys() <= wanted.keys() or set(wanted) - {*COUNTS, "insertedIds", "upsertedIds"}:
            raise ValueError("unrecognized collection batch result")
        result = collection_bulk.unified_result(fields["reply"])
        if "upsertedIds" in wanted and wanted["upsertedIds"] != result["upsertedIds"]:
            raise ValueError("unexpected upsert identifiers")
        implies(wanted, result, name + ".result")
        checks.extend(("resultCounts", "resultIdentifiers"))
    else:
        checks.append("operationStatus")
    outcome, = test["outcome"]
    if any(initial[k] != outcome[k] for k in ("collectionName", "databaseName")):
        raise ValueError("incorrect collection batch outcome target")
    check(outcome["documents"], plan.steps[-1].expect.fields["rows"], {}, name + ".final")
    return [*checks, "finalDocuments"]


def execute_collection(plan):
    return next(s.request["collection"] for s in plan.steps if s.request["api"] == collection_bulk.CREATE)


def audit(suite, data, index):
    test = data["tests"][index]
    initial, = data["initialData"]
    operation, = test["operations"]
    collection, = (e["collection"] for e in data["createEntities"] if "collection" in e)
    database, = (e["database"] for e in data["createEntities"] if "database" in e)
    if (operation["name"] != "bulkWrite" or operation["object"] != collection["id"]
            or set(operation) - {"object", "name", "arguments", "expectResult"}
            or "skipReason" in test or collection["database"] != database["id"]
            or initial["collectionName"] != collection["collectionName"]
            or initial["databaseName"] != database["databaseName"]):
        raise ValueError("unsupported published collection bulk setup")
    vector = {"suite": suite, "testIndex": index, "documents": initial["documents"],
              "arguments": operation["arguments"]}
    # Every alternative is generated before consulting expected outputs.
    branches = collection_bulk.programs(vector)
    matches, errors = [], []
    for plan in branches:
        try:
            matches.append(compare(vector, plan, initial, test))
        except (ValueError, Violation) as error:
            errors.append(str(error))
    if len(matches) != 1:
        raise ValueError(f"{suite}[{index}] requires exactly one published outcome, {errors}")
    if len(branches) > 1:
        # Independently verify the literal example and both legal API
        # alternatives. Neither the branch nor its index is an input.
        predicate = collection_bulk.published(vector)
        write, final = (s for s in predicate.steps if type(s) is PublishedCall)
        result = collection_bulk.unified_result(write.example.fields["reply"])
        implies(operation["expectResult"], result, "published summary")
        check(test["outcome"][0]["documents"], final.example.fields["rows"], {}, "published final state")
        return vector, [*matches[0], "publishedChoice"]
    return vector, matches[0]


def extract(root):
    folder = root / "src/libmongoc/tests/json/crud/unified"
    for suffix in SUFFIXES:
        suite = "bulkWrite-" + suffix
        data = json.loads((folder / (suite + ".json")).read_text())
        for index, test in enumerate(data["tests"]):
            source = {"suite": suite, "testIndex": index}
            if not applicable(data) or not applicable(test):
                yield None, {**source, "status": "other-version"}
                continue
            vector, assertions = audit(suite, data, index)
            plan = collection_bulk.published(vector)
            yield vector, {**source, "status": "checked", "assertions": assertions, "history": plan.name}
