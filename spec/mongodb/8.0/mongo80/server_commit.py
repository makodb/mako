"""An interruption on a real retryable write, before or after its commit."""

from dataclasses import replace

from . import fail_points as fp, retry_batches, retry_writes, server_faults, server_writes, stable_client
from .terms import Advanced, Binary, Contains, Kind, Long, Number, Ref, ok, require


RULE = "client.fault_commit"
INSERT_COUNT = "client.fault_insert_entries"
SAMPLE = "findOneAndUpdate"
EXAMPLES = (*retry_writes.SINGLE, retry_batches.BULK)


def preflight():
    """Read through another socket before retrying. A final state alone cannot tell the two losses apart."""
    collection = "commit_window"
    session = {"id": Binary(bytes.fromhex("ce8e47271ccb47238258f957375815af"), 4)}
    steps = []

    def send(request, expect, lane=fp.CONTROL, dropped=False, pending=None):
        steps.append(fp.probe("commit", request, expect, lane=lane, dropped=dropped, pending=pending))

    def point(mode, count, data=None):
        command = {fp.CONFIGURE: server_faults.PRIMARY, "mode": mode}
        if data is not None:
            command["data"] = data
        send({**command, "$db": "admin"}, ok(count=Number(count, True)))

    def visible(n):
        return ok(cursor=Contains({"id": Long(0), "firstBatch": [{"_id": 1, "n": n}]}))

    def value(n, *, pending=None):
        read = {"find": collection, "filter": {"_id": 1}, "$db": fp.DB}
        send(read, visible(n), fp.OTHER, pending=pending)

    entry = {"insert": collection, "documents": [{"_id": 1, "n": 0}], "$db": fp.DB}
    update = {"findAndModify": collection, "query": {"_id": 1}, "update": {"$inc": {"n": 1}}, "lsid": session}
    for before in (True, False):
        initial = int(not before)
        point({"times": 1}, initial, {"failBeforeCommitExceptionCode": 1} if before else None)
        if before:
            # A successful, unnumbered insert must leave the budget untouched.
            send(entry, ok(n=Number(1, True)), fp.WORKER)
        write = {**update, "txnNumber": Long(initial + 1), "$db": fp.DB}
        send(write, Contains({"disconnected": True}), fp.WORKER, dropped=True)
        point("off", initial + 1)
        # Disconnect can precede visibility on the other socket. Wait only on the
        # previous singleton and prove the commit before issuing any retry.
        value(initial if before else initial + 1, pending=None if before else visible(initial))
        send(write, ok(value={"_id": 1, "n": initial}), fp.WORKER)
        value(initial + 1)
    point({"times": 1}, 2, {"closeConnection": False})
    last = {**update, "txnNumber": Long(3), "$db": fp.DB}
    send(last, ok(value={"_id": 1, "n": 2}), fp.WORKER)
    point("off", 3)
    value(3)
    return tuple(steps)


def compile_program(row):
    suite, point = row["suite"], row["fault"]
    require(suite in EXAMPLES and point["configureFailPoint"] == server_faults.PRIMARY,
            "retryable member write required")
    compiler = retry_batches if suite == retry_batches.BULK else retry_writes
    plan, = stable_client.ordinary([compiler.compile_program(row)])
    steps = list(plan.steps)
    (target, call), = [(i, step) for i, step in enumerate(steps) if "writeFaults" in step.request]
    request, fields = dict(call.request), dict(call.expect.fields)
    actions = request.pop("writeFaults")
    require(fields.pop("writeFaultsApplied") == actions, "the same attempts as the driver program")
    losses = [a for a in actions if a != "send"]
    before = point.get("data") == {"failBeforeCommitExceptionCode": 1}
    require(losses == ["close" if before else "lose"] * len(losses) and losses, "distinguish the commit boundary")
    # A connection loss exposes no reply bytes. After a commit the successful retry
    # must report the original logical result, including a batch's remaining suffix.
    receipts = fields.pop("lostWriteReplies")
    require(len(receipts) == (0 if before else len(losses)), "one result per committed group")
    events = server_writes.callbacks(fields["events"], ["close" if a == "lose" else a for a in actions], [])
    for i, action in enumerate(actions):
        if action != "send":
            events[2 * i + 1]["streamSocket"] = True
        if action == "lose":
            end = events[2 * (i + 1) + 1]
            require(end["phase"] == "succeeded" and end["commandName"] == events[2 * i]["commandName"],
                    "a committed group has one successful retry")
            end["reply"] = receipts.pop(0)
    fields["attemptEvents"] = events
    rules = tuple(r for r in call.rules if r not in (retry_writes.BEFORE, retry_writes.AFTER))
    steps[target] = replace(call, rules=(*rules, RULE),
                            request={**request, "observeAttempts": True, "observeServerReplies": True,
                                     "observeAttemptErrors": True},
                            expect=replace(call.expect, fields=fields))
    steps, start = server_writes.seed_before_install(steps, target)
    first = next(s for s in steps[start:] if s.command is not None)
    require(RULE in first.rules, "install after all initial documents")
    require(steps[-1].command == "find", "read the final state before checking the control counter")
    program = server_faults.with_control(replace(plan, steps=tuple(steps)), retry_writes.PREFIX + suite,
                                         row["testIndex"], 0, point, start, len(steps), len(losses),
                                         shared=True, owner="client0")
    if suite == "insertMany" and point["mode"] == "alwaysOn":
        # The counter measures internal commit entries, not application calls.
        # An ordered multi-insert can group documents. Each lost attempt must
        # enter at least once, even if the server later tries a smaller group.
        count = Advanced(Ref(server_faults.BASE, Kind.NONNEGATIVE), len(losses))
        cleanup = server_faults.control(server_faults.disable(point), count, shared=True)
        checked = replace(cleanup, rules=(*cleanup.rules, INSERT_COUNT))
        program = replace(program, steps=program.steps[:-1] + (checked,))
    return program
