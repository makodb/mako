"""One failCommand entry on the router selected by an explicit transaction."""

from dataclasses import replace

from . import fail_points, pin_faults, pin_statements, pinning, replica, routed_txn, server_faults, stable_client
from .terms import Bind, Contains, Kind, Metric, Number, Ref, Step, fail, ok, require


SUITE = "router-faults"
PROFILE = "test-routers"
INIT = PROFILE + "-init"
ROUTED = replica.ROUTED | {PROFILE}
PAIRS = (replica.ROUTERS, replica.SHARD_ROUTERS, PROFILE)
ISOLATION = "failpoint.router"
CONTROL = "client.fault_target"
INTERRUPTION = "client.fault_router"
RUNNER = "unified/poc-transactions-mongos-pin-auto"
BODY = pinning.PREFIX + pin_statements.SUITE
TERMINAL = pinning.PREFIX + pinning.UNPIN


def bootstrap():
    """Make both endpoints reachable before arming either one."""
    history = routed_txn.bootstrap()
    steps = list(history.steps)
    rules = ("wire.frame", "wire.body", ISOLATION)
    ping = fail_points.ping()
    arm = fail_points.setting({"times": 1}, {"failCommands": ["ping"], "errorCode": 2})
    off = fail_points.setting("off")
    second = routed_txn.SecondRouter
    for owner, other, before in ((Step, second, 0), (second, Step, 1)):
        steps.extend([
            owner(rules, arm, ok(count=Number(0, True))),
            other(rules, ping, ok()),
            other(rules, off, ok(count=Number(before, True))),
            owner(rules, ping, fail(2)),
            owner(rules, off, ok(count=Number(1, True))),
            owner(rules, ping, ok()),
        ])
    return replace(history, name=INIT, profile=PROFILE, steps=tuple(steps))


def target(command, count):
    call = server_faults.control(command, count, shared=True)
    request = {**call.request, "api": "mongoc_client_command_simple_with_server_id"}
    fields = {**call.expect.fields, "server": routed_txn.SERVER}
    return replace(call, rules=(CONTROL,), request=request, expect=replace(call.expect, fields=fields))


def compile_program(row):
    body = row["suite"] == pin_statements.SUITE
    model = pin_statements if body else pinning
    plan, = stable_client.ordinary([model.compile_program(row)[0]])
    steps = list(plan.steps)
    (i, call), = [(j, s) for j, s in enumerate(steps) if "routerFault" in s.request]
    sample = max(j for j, s in enumerate(steps[:i]) if s.request["api"] == "mongoc_client_session_get_server_id")
    require(steps[sample].expect.fields["value"] == routed_txn.SERVER
            and all(s.command is None for s in steps[sample + 1:i]), "sample the current pinned router")
    end, = [j for j, s in enumerate(steps) if s.request["api"] == "mongoc_client_session_destroy"]
    require(sample < i < end, "one interrupted command on an active transaction")
    request, fields = dict(call.request), dict(call.expect.fields)
    action = request.pop("routerFault")
    require(action == pin_faults.action(row["fault"], call.command)
            and fields.pop("routerApplied") == [action], "published targeted fault")
    if action != "close":
        failure = action["error"]
        fields = server_faults.server_errors(fields, failure)
        if call.command == "commitTransaction":
            failed = {**failure, "errorLabels": fields["reply"].fields["errorLabels"]}
            fields = server_faults.server_errors(fields, failed)
    rules = tuple(k for k in call.rules if k != pin_faults.TARGET) + (INTERRUPTION,)
    steps[i] = replace(call, rules=rules, request=request, expect=replace(call.expect, fields=fields))
    command = {"configureFailPoint": "failCommand", "mode": {"times": 1}, "data": row["fault"]}
    base = server_faults.BASE
    steps.insert(end, target(server_faults.OFF, Metric(Ref(base, Kind.NONNEGATIVE), 1)))
    steps.insert(sample + 1, target(command, Bind(base, Kind.NONNEGATIVE)))
    return server_faults.Native("native-" + plan.name, tuple(steps), PROFILE, plan.retry_writes, plan.retry_reads,
                                BODY if body else TERMINAL, row["testIndex"], 2, "session0")
