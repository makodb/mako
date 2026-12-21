"""Review unified literal name inputs and reconcile their assertions offline."""

import json

from examples import applicable, implies
from mongo80 import stored_keys
from mongo80.terms import check
import published_bulk


def audit(suite, data, index):
    test = data["tests"][index]
    initial, = data["initialData"]
    operation, = test["operations"]
    entities = data["createEntities"]
    client, = (e["client"] for e in entities if "client" in e)
    db, = (e["database"] for e in entities if "database" in e)
    coll, = (e["collection"] for e in entities if "collection" in e and e["collection"]["id"] == operation["object"])
    group, = test["expectEvents"]
    method = suite.removesuffix(stored_keys.SUFFIX).split("-")[0]
    if (operation["name"] != method or set(operation) - {"name", "object", "arguments", "expectResult", "expectError"}
            or "skipReason" in test or "collectionOptions" in coll
            or db["client"] != client["id"] or group["client"] != client["id"] or coll["database"] != db["id"]
            or initial["databaseName"] != db["databaseName"] or initial["collectionName"] != coll["collectionName"]):
        raise ValueError("unexpected literal name setup")
    vector = {"suite": suite, "testIndex": index, "documents": initial["documents"],
              "arguments": operation["arguments"]}
    plan = stored_keys.published(vector)
    if method == "bulkWrite":
        checks = published_bulk.compare(vector, plan, initial, test)
        return vector, plan.name, checks

    write, read = plan.steps[-2:]
    observed = write.expect.fields
    event, = observed["events"]
    wanted, = group["events"]
    command = event["command"]
    if command.fields[write.command] != write.request["collection"] or write.command != event["name"]:
        raise ValueError("literal name collection binding")
    mapped = {**command.fields, write.command: initial["collectionName"]}
    implies(wanted, {"commandStartedEvent": {"commandName": write.command, "databaseName": initial["databaseName"],
                                             "command": mapped}}, plan.name + ".event")
    if "expectError" in operation:
        if (operation["expectError"] != {"isClientError": False} or observed["success"] or "expectResult" in operation
                or observed["error"].fields["domain"] != "server"):
            raise ValueError("expected rejection after dispatch")
        result = "serverFailure"
    else:
        if not observed["success"]:
            raise ValueError("expected successful operation")
        reply = observed["reply"]
        expected = operation["expectResult"]
        if method.startswith("findOneAnd"):
            check(expected, reply.fields["value"], {}, plan.name + ".before")
            result = "beforeImage"
        else:
            if set(expected) == {"$$unsetOrMatches"}:
                expected = expected["$$unsetOrMatches"]
            implies(expected, reply, plan.name + ".result")
            result = "optionalIdentifiers" if method.startswith("insert") else "resultCounts"
    final, = test["outcome"]
    if any(initial[k] != final[k] for k in ("collectionName", "databaseName")):
        raise ValueError("literal name outcome target")
    check(final["documents"], read.expect.fields["rows"], {}, plan.name + ".final")
    return vector, plan.name, ["startedFields", result, "finalDocuments"]


def extract(root):
    folder = root / "src/libmongoc/tests/json/crud/unified"
    names = [*stored_keys.METHODS, *("bulkWrite-" + method for method in stored_keys.BULK)]
    for name in names:
        suite = name + stored_keys.SUFFIX
        data = json.loads((folder / (suite + ".json")).read_text())
        for index, test in enumerate(data["tests"]):
            key = {"suite": suite, "testIndex": index}
            if not applicable(data) or not applicable(test):
                yield None, {**key, "status": "other-version"}
                continue
            vector, history, checks = audit(suite, data, index)
            yield vector, {**key, "status": "checked", "history": history, "assertions": checks}
