"""Labeled failures, socket losses and successful acknowledgments in write attempts."""

from dataclasses import replace

from . import retry_batches, retry_client_bulk, retry_writes, runner_retries
from . import server_concern, server_faults, stable_client
from .terms import Bind, Contains, Kind, Labels, Number, Ref, ok, require


RULE = "client.fault_write"
RUNNER = "unified/poc-retryable-writes"
BATCH = (retry_batches.CONCERN, retry_batches.INSERT, retry_batches.NONE)


def command(actions, name):
    faults = [a for a in actions if a != "send"]
    require(1 <= len(faults) <= 2 and actions[:len(faults)] == faults
            and all(a == faults[0] for a in faults), "one or two identical initial write failures")
    data = {"failCommands": [name]}
    first = faults[0]
    if first == "close":
        data["closeConnection"] = True
    elif "error" in first:
        error = first["error"]
        data.update(errorCode=error["code"], errorLabels=error["errorLabels"])
    else:
        data.update(first["append"])
    return {"configureFailPoint": "failCommand", "mode": {"times": len(faults)}, "data": data}


def callbacks(events, actions, receipts):
    require(len(actions) <= len(events), "all failure actions have a matching attempt")
    pending = list(receipts)
    result = []
    for index, event in enumerate(events):
        action = actions[index] if index < len(actions) else "send"
        name, key = event["name"], f"writeRequest{index}"
        result.append({"phase": "started", "commandName": name, "requestId": Bind(key, Kind.INT64)})
        end = {"commandName": name, "requestId": Ref(key)}
        if action == "send":
            end.update(phase="succeeded", reply=ok())
        elif action == "close":
            # A missing wire reply is a failed attempt. The driver owns the local diagnostic.
            end.update(phase="failed", failure=Contains({}))
        elif "error" in action:
            error = action["error"]
            end.update(phase="failed", failure=Contains({**error, "ok": Number(0), "errmsg": Kind.NONEMPTY}))
        else:
            require(pending, "acknowledged attempt needs a command receipt")
            extra = action["append"]
            receipt = server_concern.delivered(pending.pop(0), extra["writeConcernError"])
            reply = replace(receipt, fields={**receipt.fields, "errorLabels": extra["errorLabels"]})
            end.update(phase="succeeded", reply=reply)
        result.append(end)
    require(not pending, "every receipt belongs to one issued command")
    return result


def seed_before_install(steps, target):
    """The collection bulk constructor may precede initialData in the fast client history."""
    seeds = [i for i, step in enumerate(steps[:target]) if step.command is not None]
    if not seeds:
        return steps, 0
    i, = seeds
    seed = steps.pop(i)
    require(seed.request["api"] == "mongoc_collection_insert_many" and not seed.request.get("opts"),
            "one separate initialData insert")
    event, = seed.expect.fields["events"]
    command = event["command"]
    wc = {"writeConcern": {"w": "majority"}}
    observed = {**event, "command": replace(command, fields={**command.fields, **wc})}
    seed = replace(seed, request={**seed.request, "clientSlot": 1, "opts": wc},
                   expect=replace(seed.expect, fields={**seed.expect.fields, "events": [observed]}))
    return [server_faults.actor(), seed, *steps], 2


def native(plan, suite, index, owner, published=None):
    plan, = stable_client.ordinary([plan])
    steps = list(plan.steps)
    (target, call), = [(i, s) for i, s in enumerate(steps) if "writeFaults" in s.request]
    request, fields = dict(call.request), dict(call.expect.fields)
    actions = request.pop("writeFaults")
    require(fields.pop("writeFaultsApplied") == actions, "applied write schedule")
    fault = command(actions, call.command)
    require(published is None or published == fault, "the designated failCommand must explain the schedule")
    fields["attemptEvents"] = callbacks(fields["events"], actions, fields.pop("lostWriteReplies"))
    if retry_client_bulk.TOP in call.rules and "errorCode" in fault["data"]:
        # Preserve constraints on the labels and domain, excluding relay-only text and BSON ok width.
        error = {**actions[0]["error"], "errorLabels": Labels((retry_client_bulk.LABEL,))}
        fields["exception"] = server_faults.server_errors(fields["exception"], error)
    steps[target] = replace(call, rules=(*call.rules, RULE),
                            request={**request, "observeAttempts": True, "observeServerReplies": True},
                            expect=replace(call.expect, fields=fields))
    steps, start = seed_before_install(steps, target)
    end = len(steps) - 1
    first = next(s for s in steps[start:end] if s.command is not None)
    require(RULE in first.rules, "initialData precedes the installed fault")
    return server_faults.with_control(replace(plan, steps=tuple(steps)), suite, index, 0, fault, start, end,
                                      fault["mode"]["times"], shared=True, owner=owner)


def compile_program(row):
    suite = row["suite"]
    require(suite in (*BATCH, *retry_client_bulk.SUITES), "selected retryable write suite")
    program = retry_batches if suite in BATCH else retry_client_bulk
    owner = "client0" if row.get("retryWrites", True) else "clientRetryWritesFalse"
    return native(program.compile_program(row), retry_writes.PREFIX + suite, row["testIndex"], owner, row["fault"])


def runner(index):
    owner = "client1" if index == 4 else "client0"
    return native(runner_retries.insert(index), RUNNER, index, owner)
