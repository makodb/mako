"""Extract sharded transaction inputs. Audit session assertions separately."""

import json

from examples import require_success
from mongo80 import pin_faults, pinning as model, routed_txn
from mongo80.terms import Labels, Long
from unified import eligible


SESSION, CLIENT, COLL = "session0", "client0", "test"
OBSERVATIONS = ("assertSessionPinned", "assertSessionUnpinned")


def target(op):
    setup = op["arguments"]["failPoint"]
    data = setup["data"]
    if op != {"name": "targetedFailPoint", "object": "testRunner",
              "arguments": {"session": SESSION, "failPoint": {"configureFailPoint": "failCommand",
                                                             "mode": {"times": 1}, "data": data}}}:
        raise ValueError("expected one session-targeted fault")
    return data


def inputs(data, suite, index):
    test = data["tests"][index]
    gate = eligible(data, test)
    db = "mongos-unpin-db"
    if (gate["gate"] != "candidate" or gate["ordinary"] != ["sharded"]
            or set(test) - {"description", "operations", "runOnRequirements"}
            or test.get("runOnRequirements") != ([{"serverless": "forbid"}] if index in (0, 2) else None)
            or data["initialData"] != [{"databaseName": db, "collectionName": COLL, "documents": []}]
            or data["createEntities"] != [
                {"client": {"id": CLIENT, "useMultipleMongoses": True}},
                {"database": {"id": "database0", "client": CLIENT, "databaseName": db}},
                {"collection": {"id": "collection0", "database": "database0", "collectionName": COLL}},
                {"session": {"id": SESSION, "client": CLIENT}}]):
        raise ValueError("unreviewed pinning profile or actors")
    steps = []
    fault = None
    for op in test["operations"]:
        if set(op) - {"name", "object", "arguments", "expectError"}:
            raise ValueError("unexpected pinning operation fields")
        name, args = op["name"], dict(op.get("arguments", {}))
        if name == "targetedFailPoint":
            if fault is not None or len(steps) != 2:
                raise ValueError("misplaced transaction fault")
            fault = target(op)
            continue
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
    row = {"suite": suite, "testIndex": index, "steps": steps}
    if fault is not None:
        row["fault"] = fault
    return row


def commit_error(step, check):
    fields = step.expect.fields
    if (set(check) != {"errorCode", "errorLabelsContain", "errorLabelsOmit"} or step.command != "commitTransaction"
            or fields["success"] is not False or fields["reply"].fields["code"] != check["errorCode"]
            or fields["reply"].fields["errorLabels"] != Labels(tuple(check["errorLabelsContain"]),
                                                               tuple(check["errorLabelsOmit"]))
            or fields["commitLabels"] != {**dict.fromkeys(check["errorLabelsContain"], True),
                                         **dict.fromkeys(check["errorLabelsOmit"], False)}):
        raise ValueError("commit error or label mismatch")
    return "commitError"


def fault_placement(step, op):
    action = pin_faults.action(target(op), step.command)
    if step.request.get("routerFault") != action or step.expect.fields.get("routerApplied") != [action]:
        raise ValueError("missing one targeted fault")
    return "targetedFault"


def audit_owner(op, step):
    value = routed_txn.SERVER if op["name"] == "assertSessionPinned" else Long(0)
    if (step.request != {"api": "mongoc_client_session_get_server_id"}
            or step.expect.fields["value"] != value):
        raise ValueError("missing published session ownership check")
    return "sessionOwner"


def audit(plan, offsets, test):
    checked = []
    ops = list(test["operations"])
    if ops[2]["name"] == "targetedFailPoint":
        checked.append(fault_placement(plan.steps[offsets[2]], ops.pop(2)))
    for op, i in zip(ops, offsets, strict=True):
        step = plan.steps[i]
        if "expectError" in op:
            checked.append(commit_error(step, op["expectError"]))
            continue
        require_success(step)
        if op["name"] in OBSERVATIONS:
            checked.append(audit_owner(op, step))
        else:
            checked.append("operationStatus")
    return list(dict.fromkeys(checked))


def extract(root):
    suite = model.UNPIN
    name = model.PREFIX + suite
    data = json.loads((root / "src/libmongoc/tests/json" / (name + ".json")).read_text())
    for index in range(len(data["tests"])):
        row = inputs(data, suite, index)
        plan, offsets = model.compile_program(row)
        yield row, {"suite": name, "testIndex": index, "status": "checked", "history": plan.name,
                    "assertions": audit(plan, offsets, data["tests"][index])}
