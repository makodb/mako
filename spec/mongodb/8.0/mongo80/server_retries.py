"""Control server-side lookup errors and socket loss on the client named by each case."""

from dataclasses import replace

from . import fail_points, grid_retries, runner_retries, runner_sessions, server_faults, stable_client, transaction_faults
from .terms import require

READ = "client.fault_read"
SESSION = "client.fault_session"
READS = "unified/poc-retryable-reads"
SESSIONS = "unified/poc-sessions"
TRANSACTIONS = "transactions/unified/"


def detach(plan, key, evidence, rule, *, remove=()):
    """Retain the public observations. Count server entries in place of relay receipts."""
    (i, call), = [(i, s) for i, s in enumerate(plan.steps) if key in s.request]
    request, fields = dict(call.request), dict(call.expect.fields)
    action = request.pop(key)
    receipt = fields.pop(evidence)
    steps = list(plan.steps)
    rules = tuple(k for k in call.rules if k not in remove) + (rule,)
    steps[i] = replace(call, rules=rules, request=request, expect=replace(call.expect, fields=fields))
    return replace(plan, steps=tuple(steps)), i, action, receipt


def fail(command, count=1, **data):
    return {fail_points.CONFIGURE: fail_points.POINT, "mode": {"times": count},
            "data": {"failCommands": [command], **data}}


def read(plan, suite, index, *, grid):
    plan, = stable_client.ordinary([plan])
    key = "findFaults" if grid else "readFaults"
    plan, i, actions, observed = detach(plan, key, key + "Applied", READ, remove=("client.grid_inject",))
    call = plan.steps[i]
    fault, n = actions[0], len(actions)
    require(actions == observed == [fault] * n and 1 <= n <= 1 + int(plan.retry_reads),
            "bounded homogeneous read failures")
    require(len(call.expect.fields["events"]) == 1 + int(plan.retry_reads), "initial read and optional retry")
    require(fault == "close" or type(fault) is int and fault in grid_retries.CODES, "retryable read interruption")
    data = {"closeConnection": True} if fault == "close" else {"errorCode": fault}
    # GridFS creates client1 at operation zero when retries are disabled.
    # The runner read examples always name client0 as the control entity.
    create = grid and not plan.retry_reads
    return server_faults.with_control(plan, suite, index, int(create), fail(call.command, n, **data),
                                      i, len(plan.steps), n, shared=grid or plan.retry_reads,
                                      owner="client1" if create else "client0")


def session():
    plan = runner_sessions.histories()[2]
    plan, i, action, interrupted = detach(plan, "interruptSession", "interruptedCommand", SESSION)
    require(action is True and interrupted == "insert" and plan.steps[i].command == interrupted,
            "one interrupted explicit insert")
    # Do not lease a server session from the application pool for seeding or readback.
    steps = list(plan.steps)
    for pos in (0, -1):
        steps[pos] = replace(steps[pos], request={**steps[pos].request, "clientSlot": 1})
    plan = replace(plan, steps=(server_faults.actor(), *steps))
    start = next(j for j, s in enumerate(plan.steps) if s.request["api"] == "mongoc_client_session_get_dirty")
    return server_faults.with_control(plan, SESSIONS, 2, 0, fail(interrupted, closeConnection=True), start,
                                      len(plan.steps) - 1, 1, shared=True, owner="client0")


def transaction(command):
    suite, index = transaction_faults.CASES[command]
    plan, = stable_client.ordinary([transaction_faults.interrupted(command)])
    plan, i, action, interrupted = detach(plan, "closeRequest", "closedRequest", SESSION,
                                         remove=(transaction_faults.CLOSE,))
    require(action == interrupted == command == plan.steps[i].command, "one interrupted statement")
    start = next(j for j, s in enumerate(plan.steps) if s.request["api"] == "mongoc_client_session_start_transaction")
    abort = next(j for j, s in enumerate(plan.steps) if s.command == "abortTransaction")
    return server_faults.with_control(plan, TRANSACTIONS + suite, index, int(command == "find"),
                                      fail(command, closeConnection=True), i if command == "find" else start,
                                      abort + 1, 1, shared=True, owner="client0")


def histories():
    for case in grid_retries.cases():
        if case.count:
            yield read(case.compile()[0], case.suite, case.index, grid=True)
    for index in range(5):
        yield read(runner_retries.read(index), READS, index, grid=False)
    yield session()
    for command in transaction_faults.CASES:
        yield transaction(command)
