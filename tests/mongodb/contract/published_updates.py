"""Audit the published update pipelines and pre-dispatch validation failures."""

from copy import deepcopy
import json

from examples import applicable, implies
from mongo80 import collection_bulk, descriptions, update_programs
from mongo80.terms import check
from published_bulk import COUNTS, execute_collection


def audit(suite, data, i):
    test = data["tests"][i]
    operation, = test["operations"]
    method = operation["name"]
    args = deepcopy(operation["arguments"])
    initial, = data["initialData"]
    entities = data["createEntities"]
    client, = (e["client"] for e in entities if "client" in e)
    database, = (e["database"] for e in entities if "database" in e)
    collection, = (e["collection"] for e in entities if "collection" in e)
    group, = test["expectEvents"]
    target = client if method == "clientBulkWrite" else collection
    if (operation["object"] != target["id"] or group["client"] != client["id"]
            or collection["database"] != database["id"] or database["client"] != client["id"]
            or initial["databaseName"] != database["databaseName"]
            or initial["collectionName"] != collection["collectionName"] or "skipReason" in test):
        raise ValueError("unrecognized update entities")
    if method == "clientBulkWrite":
        model, = args["models"]
        fields, = model.values()
        if fields.pop("namespace") != initial["databaseName"] + "." + initial["collectionName"]:
            raise ValueError("client write to different namespace")
    item = {"suite": suite, "testIndex": i, "method": method,
            "documents": initial["documents"], "arguments": args}
    plan = update_programs.published(item)
    if suite == update_programs.PIPELINES:
        step, = [s for s in plan.steps if "client.pipeline_program" in s.rules]
        fields = step.expect.fields
        started, = fields["events"]
        cmd = started["command"].fields
        name = step.command
        bulk = step.request["api"] == collection_bulk.PREFIX + "execute"
        success = (fields["server"] == descriptions.IDENTITY and not fields["reply"].fields["writeErrors"]
                   if bulk else fields["success"])
        if (cmd[name] != (execute_collection(plan) if bulk else step.request["collection"])
                or not success or "expectError" in operation):
            raise ValueError("invalid pipeline target or reply")
        mapped = {**cmd, name: initial["collectionName"]}
        implies(group["events"], [{"commandStartedEvent": {"commandName": name, "command": mapped,
                                                           "databaseName": initial["databaseName"]}}], plan.name)
        checks = ["startedFields"]
        if "expectResult" in operation:
            result = fields["reply"].fields
            if bulk:
                result = {k: result[v] for k, v in COUNTS.items()}
            implies(operation["expectResult"], result, plan.name + ".counts")
            checks.append("resultCounts")
        else:
            checks.append("operationStatus")
    else:
        steps = plan.steps[1:-1]
        rejection, = [s for s in steps if "client.reject_program" in s.rules]
        result = rejection.expect.fields
        issue = result["error"].fields if "error" in result else result
        if (operation.get("expectError") != {"isClientError": True} or "expectResult" in operation
                or group["events"] or any(s.expect.fields["events"] for s in steps)
                or issue.get("invalidArgument") is not True
                or not any(result.get(k) is False for k in ("success", "queued", "appended"))):
            raise ValueError("invalid update must be refused before dispatch")
        checks = ["clientFailure", "noEvents"]
    final, = test["outcome"]
    if any(initial[k] != final[k] for k in ("collectionName", "databaseName")):
        raise ValueError("unrecognized readback target")
    check(final["documents"], plan.steps[-1].expect.fields["rows"], {}, plan.name + ".final")
    return item, plan.name, [*checks, "finalDocuments"]


def extract(root):
    folder = root / "src/libmongoc/tests/json/crud/unified"
    for suite in (update_programs.PIPELINES, *update_programs.REJECTIONS):
        data = json.loads((folder / (suite + ".json")).read_text())
        for index, test in enumerate(data["tests"]):
            if not applicable(data) or not applicable(test):
                raise ValueError("unreviewed update program gate")
            vector, history, checks = audit(suite, data, index)
            yield vector, {"suite": suite, "testIndex": index, "status": "checked",
                           "history": history, "assertions": checks}
