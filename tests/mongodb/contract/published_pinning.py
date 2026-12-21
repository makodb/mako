"""Extract sharded transaction inputs. Audit session assertions separately."""

import json

from examples import require_success
from mongo80 import pinning as model, routed_txn
from mongo80.terms import Long
from unified import eligible


SESSION, CLIENT, COLL = "session0", "client0", "test"
OBSERVATIONS = ("assertSessionPinned", "assertSessionUnpinned")


def inputs(data, suite, index):
    test = data["tests"][index]
    gate = eligible(data, test)
    db = "mongos-unpin-db"
    if (gate["gate"] != "candidate" or gate["ordinary"] != ["sharded"]
            or set(test) != {"description", "operations"}
            or data["initialData"] != [{"databaseName": db, "collectionName": COLL, "documents": []}]
            or data["createEntities"] != [
                {"client": {"id": CLIENT, "useMultipleMongoses": True}},
                {"database": {"id": "database0", "client": CLIENT, "databaseName": db}},
                {"collection": {"id": "collection0", "database": "database0", "collectionName": COLL}},
                {"session": {"id": SESSION, "client": CLIENT}}]):
        raise ValueError("unreviewed pinning profile or actors")
    steps = []
    for op in test["operations"]:
        if set(op) - {"name", "object", "arguments"}:
            raise ValueError("unexpected pinning operation fields")
        name, args = op["name"], dict(op.get("arguments", {}))
        if name in OBSERVATIONS:
            if op["object"] != "testRunner" or args != {"session": SESSION}:
                raise ValueError("wrong session accessor")
            name, args = model.SAMPLE, {}
        elif name in ("insertOne", "find"):
            if op["object"] != "collection0" or args.pop("session", None) != SESSION:
                raise ValueError("wrong collection session")
        elif op["object"] != SESSION:
            raise ValueError("wrong transaction owner")
        steps.append({"name": name, "arguments": args})
    return {"suite": suite, "testIndex": index, "steps": steps}


def audit(plan, offsets, test):
    checked = []
    for op, i in zip(test["operations"], offsets, strict=True):
        step = plan.steps[i]
        require_success(step)
        if op["name"] in OBSERVATIONS:
            value = routed_txn.SERVER if op["name"] == "assertSessionPinned" else Long(0)
            if (step.request != {"api": "mongoc_client_session_get_server_id"}
                    or step.expect.fields["value"] != value):
                raise ValueError("missing published session ownership check")
            checked.append("sessionOwner")
        else:
            checked.append("operationStatus")
    return list(dict.fromkeys(checked))


def extract(root):
    suite = model.UNPIN
    name = model.PREFIX + suite
    data = json.loads((root / "src/libmongoc/tests/json" / (name + ".json")).read_text())
    for index in model.NORMAL:
        row = inputs(data, suite, index)
        plan, offsets = model.compile_program(row)
        yield row, {"suite": name, "testIndex": index, "status": "checked", "history": plan.name,
                    "assertions": audit(plan, offsets, data["tests"][index])}
