"""Map published write failures onto synthetic commands and one real cursor."""

import json

from examples import implies
from mongo80 import write_responses as model
from mongo80.terms import check
from unified import eligible


def audit_peer(method, test, client, collection):
    setup, action = test["operations"]
    case = model.Case(method)
    plan, (failure,) = case.compile()
    call, = [s for s in plan.steps if s.command]
    data = call.expect.fields
    if (case not in model.CASES or action["object"] != collection["id"] or action["name"] != method
            or call.request["api"] != model.METHODS[method] or setup["name"] != "failPoint"
            or setup["object"] != "testRunner" or setup["arguments"]["client"] != client["id"]):
        raise ValueError("unrecognized error response setup")
    check(case.arguments(), action["arguments"], {}, plan.name + ".arguments")
    check({"configureFailPoint": "failCommand", "mode": {"times": 1},
           "data": {"failCommands": [call.command], "errorCode": failure["code"]}},
          setup["arguments"]["failPoint"], {}, plan.name + ".setup")
    raw, = data["reply"].fields["errorReplies"]
    code = data["code"] if method == "bulkWrite" else data["error"].fields["code"]
    if raw != failure or code != failure["code"]:
        raise ValueError("missing raw response")
    implies(action["expectError"], {"errorCode": code, "errorResponse": raw}, plan.name)
    return plan.name


def extract(root):
    folder = root / "src/libmongoc/tests/json/crud/unified"
    for method in (*model.METHODS, "aggregate-merge"):
        suite = method + "-errorResponse"
        data = json.loads((folder / (suite + ".json")).read_text())
        [test] = data["tests"]
        gate = eligible(data, test)
        entities = data["createEntities"]
        client, = (e["client"] for e in entities if "client" in e)
        database, = (e["database"] for e in entities if "database" in e)
        collection, = (e["collection"] for e in entities if "collection" in e)
        if (gate["gate"] != "candidate" or "single" not in gate["ordinary"]
                or database["client"] != client["id"] or collection["database"] != database["id"]):
            raise ValueError("unexpected error response profile")
        item = None
        if method == "aggregate-merge":
            [initial] = data["initialData"]
            [operation] = test["operations"]
            if (operation["name"] != "aggregate" or operation["object"] != database["id"]
                    or initial["databaseName"] != database["databaseName"]
                    or initial["collectionName"] != collection["collectionName"]
                    or collection["collectionName"] != "test"):
                raise ValueError("unexpected merge setup")
            item = {"documents": initial["documents"], **operation["arguments"]}
            plan = model.cursor(item)
            history = plan.name
            fields = plan.steps[1].expect.fields
            error = fields["error"].fields
            if fields["success"] or fields["rows"] or error["domain"] != "server":
                raise ValueError("missing cursor failure")
            implies(operation["expectError"], {"errorCode": error["code"], "errorResponse": fields["errorReply"]},
                    history)
        else:
            history = audit_peer(method, test, client, collection)
        yield item, {"suite": suite, "testIndex": 0, "status": "checked", "history": history,
                     "assertions": ["errorCode", "errorReply"]}
