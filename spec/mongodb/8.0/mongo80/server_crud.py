"""Published command failures on an isolated standalone with physical readback."""

from dataclasses import replace

from . import bulk, bulk_failures, estimated, server_faults, server_writes, stable_client, write_responses
from .client import Client
from .terms import Bind, Contains, IfPresent, Kind, Number, Ref, fail, ok, require


PREFIX = "crud/unified/"
COUNT = "estimatedDocumentCount"
RULE = "client.fault_crud"
LOCAL = "client.fault_crud_bulk"
SEED = [{"_id": i, "x": 11 * i} for i in range(1, 4)]
CASES = {
    **{(case.method + "-errorResponse", 0): case for case in write_responses.CASES},
    (bulk_failures.REPLY, 0): bulk_failures.Case("response"),
    (bulk_failures.SUITE, 3): bulk_failures.Case("command"),
    (bulk_failures.SUITE, 5): bulk_failures.Case("concern"),
    (COUNT, 3): estimated.Case(False),
    (COUNT, 4): estimated.Case(True),
}


def setup(suite):
    if suite == COUNT:
        return "edc-tests", {"retryReads": False}
    if suite == bulk_failures.SUITE:
        return "crud-tests", {"retryWrites": False}
    return None, {}


def audit(suite, index):
    if suite == COUNT:
        return "oneCountCommand"
    return "writeConcernError" if (suite, index) == (bulk_failures.SUITE, 5) else "errorCode"


def operation(call, case):
    fields = dict(call.expect.fields)
    start, = fields["events"]
    shape = start["command"]
    # An isolated peer does not advertise sessions. A live standalone may support implicit sessions.
    if "lsid" in shape.absent:
        shape = replace(shape, fields={**shape.fields, "lsid": IfPresent(Contains({"id": Kind.UUID4}))},
                        absent=tuple(k for k in shape.absent if k != "lsid"))
        fields["events"] = [{**start, "command": shape}]
    name, key = call.command, "crudFaultRequest"
    begin = {"commandName": name, "phase": "started", "requestId": Bind(key, Kind.INT64)}
    finish = {"commandName": name, "requestId": Ref(key)}
    request = {**call.request, "observeAttempts": True, "observeServerReplies": True}
    if case == estimated.Case(True):
        data = {"closeConnection": True}
        request["observeAttemptErrors"] = True
        fields["error"] = Contains({**fields["error"].fields, "streamSocket": True})
        finish.update(phase="failed", failure=Contains({}), streamSocket=True)
    elif case == bulk_failures.Case("concern"):
        issue = bulk_failures.CONCERN
        data = {"writeConcernError": issue}
        counts = {k: Number(int(k == "nInserted"), True) for k in bulk.COUNTS}
        receipt = ok(**counts)
        receipt = replace(receipt, fields={**receipt.fields, "writeConcernError": Contains(issue)},
                          absent=("writeErrors",))
        finish.update(phase="succeeded", reply=receipt)
    else:
        data = {"errorCode": 8}
        error = fail(8)
        finish.update(phase="failed", failure=error)
        if type(case) is write_responses.Case:
            fields["reply"] = Contains({"errorReplies": [error]})
        elif type(case) is bulk_failures.Case:
            fields["exception"] = {**fields["exception"], "errorReply": error}
    fields["attemptEvents"] = [begin, finish]
    command = {"configureFailPoint": "failCommand", "mode": {"times": 1},
               "data": {"failCommands": [name], **data}}
    return replace(call, rules=(RULE,), request=request, expect=replace(call.expect, fields=fields)), command


def compile_program(suite, index):
    case = CASES[suite, index]
    plan, _ = case.compile()
    (i, call), = [(i, s) for i, s in enumerate(plan.steps) if s.command is not None]
    steps = [replace(s, rules=(LOCAL,)) for s in plan.steps]
    steps[i], command = operation(call, case)
    database, _ = setup(suite)
    client = Client(plan.name)
    if call.command == "bulkWrite":
        client.collection = plan.name
    else:
        client.collection = call.expect.fields["events"][0]["command"].fields[call.command]
    if database:
        client.insert(SEED, many=True)
        steps.insert(0, client.calls.pop())
        i += 1
    steps, start = server_writes.seed_before_install(steps, i)
    if case == bulk_failures.Case("concern"):
        doc = call.request["models"][0]["insertOne"]["document"]
        client.insert([doc])
        client.calls.pop()
    client.find({}, sort={"_id": 1})
    steps.extend(client.calls)
    amended, = stable_client.ordinary([replace(plan, steps=tuple(steps))])
    require(amended.profile == "standalone" and amended.steps[-1].command == "find", "isolated final read")
    return server_faults.with_control(amended, PREFIX + suite, index, 0, command, start, len(steps) - 1,
                                      1, shared=True, owner="client0")
