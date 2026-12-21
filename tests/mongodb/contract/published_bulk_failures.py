"""Check published exception assertions after computing all state from inputs."""

from copy import deepcopy
import json

from examples import implies
from mongo80 import bulk_failures as model
from mongo80.terms import check
from unified import eligible


def normalized(arguments):
    args = deepcopy(arguments)
    for write in args["models"]:
        fields, = write.values()
        if fields.pop("namespace") != "crud-tests.coll0":
            raise ValueError("unknown bulk failure namespace")
    return args


def audit_reply(suite, action, setup):
    [fail] = setup
    config = fail["arguments"]
    fp = config["failPoint"]
    fault = fp["data"]
    if (fail["name"] != "failPoint" or fail["object"] != "testRunner"
            or config["client"] != action["object"] or fp["configureFailPoint"] != "failCommand"
            or fp["mode"] != {"times": 1} or fault["failCommands"] != ["bulkWrite"]):
        raise ValueError("unsupported published bulk failure setup")
    mode = "concern" if "writeConcernError" in fault else "response" if suite == model.REPLY else "command"
    peer = model.Case(mode)
    plan, (reply,) = peer.compile()
    call, = plan.steps
    request = {k: v for k, v in call.request.items() if k != "api"}
    bound = deepcopy(request)
    for op in bound["models"]:
        params, = op.values()
        if params["namespace"] != "contract." + plan.name:
            raise ValueError("unexpected synthetic namespace")
        params["namespace"] = "crud-tests.coll0"
    check(action["arguments"], bound, {}, plan.name + ".arguments")
    fields = call.expect.fields
    exc = fields["exception"]
    wanted = action["expectError"]
    if peer not in model.CASES or fields["success"]:
        raise ValueError("missing synthetic exception")
    if mode == "concern":
        if fault != {"failCommands": ["bulkWrite"], "writeConcernError": reply["writeConcernError"]}:
            raise ValueError("unexpected concern failure")
        implies(wanted, {"expectResult": fields["result"], "writeConcernErrors": [exc["writeConcernErrors"]["0"]]},
                plan.name)
        return plan.name, ["insertedResult", "writeConcernError"]
    if (fault != {"failCommands": ["bulkWrite"], "errorCode": reply["code"]}
            or exc["errorReply"] != reply or "result" not in call.expect.absent):
        raise ValueError("unknown command failure")
    implies(wanted, {"errorCode": exc["code"], "errorResponse": exc["errorReply"]}, plan.name)
    return plan.name, ["errorCode"] + (["errorReply"] if mode == "response" else [])


def audit_live(index, initial, test, action):
    item = {"testIndex": index, "documents": initial["documents"], "arguments": normalized(action["arguments"])}
    plan, = model.histories([item])
    _, call, read = plan.steps
    fields = call.expect.fields
    exc = fields["exception"]
    wanted = action["expectError"]
    if fields["success"]:
        raise ValueError("expected bulk exception")
    if wanted.get("isClientError"):
        if (set(wanted) - {"isClientError", "errorContains"} or fields["events"]
                or not exc.fields["invalidArgument"] or wanted.get("errorContains", "") not in exc.fields["message"]
                or "result" not in call.expect.absent):
            raise ValueError("missing pre-dispatch bulk error")
        checks = ["clientFailure", "noEvents"]
    else:
        if exc["topLevelError"] or set(wanted) != {"writeErrors", "expectResult"}:
            raise ValueError("unrecognized partial result")
        implies(wanted["writeErrors"], exc["writeErrors"], plan.name + ".errors")
        if "result" in fields:
            implies(wanted["expectResult"], fields["result"], plan.name + ".partial")
        elif "result" not in call.expect.absent or wanted["expectResult"] != {"$$unsetOrMatches": {}}:
            raise ValueError("missing reported partial result")
        checks = ["writeErrors", "partialResult"]
    if "outcome" in test:
        final, = test["outcome"]
        if any(initial[k] != final[k] for k in ("databaseName", "collectionName")):
            raise ValueError("wrong bulk outcome namespace")
        check(final["documents"], read.expect.fields["rows"], {}, plan.name + ".final")
        checks.append("finalDocuments")
    return item, plan.name, checks


def extract(root):
    folder = root / "src/libmongoc/tests/json/crud/unified"
    for suite in (model.SUITE, model.REPLY):
        data = json.loads((folder / (suite + ".json")).read_text())
        [client] = [e["client"] for e in data["createEntities"] if "client" in e]
        if suite == model.SUITE:
            initial, = data["initialData"]
            if (client["uriOptions"] != {"retryWrites": False}
                    or initial["databaseName"] + "." + initial["collectionName"] != "crud-tests.coll0"):
                raise ValueError("unsupported client bulk setup")
        for index, test in enumerate(data["tests"]):
            gate = eligible(data, test)
            *setup, action = test["operations"]
            if (gate["gate"] != "candidate" or "single" not in gate["ordinary"]
                    or action["name"] != "clientBulkWrite" or action["object"] != client["id"]):
                raise ValueError("unexpected bulk failure profile")
            if setup:
                item = None
                name, assertions = audit_reply(suite, action, setup)
            elif suite == model.SUITE:
                item, name, assertions = audit_live(index, initial, test, action)
            else:
                raise ValueError("missing bulk command failure setup")
            yield item, {"suite": suite, "testIndex": index, "history": name,
                         "status": "checked", "assertions": assertions}
