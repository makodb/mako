"""Source audit for transactions that share numbering or contain client bulks."""

from copy import deepcopy
import json

from examples import implies, require_success
from mongo80 import transaction_writes as model
from mongo80.terms import TextIncludes, check
from published_commits import audit_events
from unified import eligible


def inputs(suite, data, index):
    source, = data["initialData"]
    test = data["tests"][index]
    gate = eligible(data, test)
    if gate["gate"] != "candidate" or "replicaset" not in gate["ordinary"]:
        raise ValueError("invalid transaction write profile")
    client = {"id": "client0", "observeEvents": ["commandStartedEvent"]}
    actors = [{"client": client},
              {"database": {"id": "database0", "client": "client0", "databaseName": source["databaseName"]}},
              {"collection": {"id": "collection0", "database": "database0", "collectionName": source["collectionName"]}},
              {"session": {"id": "session0", "client": "client0"}}]
    if suite == model.MIXED:
        client["useMultipleMongoses"] = False
    else:
        actors += [{"client": {"id": "client_with_wmajority", "uriOptions": {"w": "majority"},
                               "observeEvents": ["commandStartedEvent"]}},
                   {"session": {"id": "session_with_wmajority", "client": "client_with_wmajority"}}]
    owner = test["operations"][0]["object"]
    if (data["createEntities"] != actors or owner not in ("session0", "session_with_wmajority")
            or suite == model.MIXED and owner != "session0"):
        raise ValueError("unknown transaction clients")
    steps = []
    for item in test["operations"]:
        if set(item) - {"name", "object", "arguments", "expectResult", "expectError"}:
            raise ValueError("unexpected transaction write metadata")
        name = item["name"]
        args = deepcopy(item.get("arguments", {}))
        if name in ("clientBulkWrite", "insertOne", "insertMany"):
            target = owner.replace("session", "client") if name == "clientBulkWrite" else "collection0"
            if item["object"] != target or args.pop("session") != owner:
                raise ValueError("unexpected transaction statement owner")
        elif item["object"] != owner:
            raise ValueError("mixed transaction sessions")
        steps.append({"name": name, "arguments": args})
    vector = {"suite": suite, "testIndex": index, "namespace": source["databaseName"] + "." + source["collectionName"],
              "majority": owner == "session_with_wmajority", "documents": source["documents"], "steps": steps}
    return vector, owner


def operation(raw, step):
    fields = step.expect.fields
    if "expectError" in raw:
        issue = fields["exception"].fields
        message = issue["message"]
        if (raw["expectError"] != {"isClientError": True, "errorContains": model.ERROR} or fields["events"]
                or not issue["topLevelError"] or not issue["invalidArgument"] or fields["success"] is not False
                or type(message) is not TextIncludes or model.ERROR not in message.fragments):
            raise ValueError("missing local transaction bulk error")
        return "concernConflict"
    require_success(step)
    if "expectResult" not in raw:
        return "operationStatus"
    expected = raw["expectResult"]
    if raw["name"] == "clientBulkWrite":
        implies(expected, fields["result"], "transaction bulk result")
    else:
        if set(expected) != {"$$unsetOrMatches"}:
            raise ValueError("unexpected insert result matcher")
        implies(expected["$$unsetOrMatches"], fields["reply"], "transaction insert result")
    return "writeResults"


def extract(root):
    for suite, n in ((model.BULK, 3), (model.MIXED, 1)):
        path = model.PREFIX + suite
        data = json.loads((root / "src/libmongoc/tests/json" / (path + ".json")).read_text())
        source, = data["initialData"]
        for i in range(n):
            vector, owner = inputs(suite, data, i)
            plan, offsets = model.compile_program(vector)
            test = data["tests"][i]
            observed = [plan.steps[k] for k in offsets]
            assertions = [operation(raw, step) for raw, step in zip(test["operations"], observed, strict=True)]
            assertions += audit_events(owner, source, test, plan, observed)
            if "outcome" in test:
                final, = test["outcome"]
                if any(final[k] != source[k] for k in ("collectionName", "databaseName")):
                    raise ValueError("transaction write outcome namespace")
                check(final["documents"], plan.steps[-1].expect.fields["rows"], {}, plan.name)
                assertions.append("finalDocuments")
            yield vector, {"suite": path, "testIndex": i, "history": plan.name, "status": "checked",
                           "assertions": list(dict.fromkeys(assertions))}
