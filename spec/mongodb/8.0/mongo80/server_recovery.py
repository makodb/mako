"""Apply the SDAM examples at the server, retaining the independent relay observations."""

from dataclasses import replace

from . import fail_points, monitor_recovery as recovery, server_faults
from .terms import Bind, Kind, Metric, OneOf, Ref, require


CONTROL = "client.fault_recovery_control"
INITIAL = "client.fault_monitor_start"
ESTABLISHED = "client.fault_monitor_check"
APPLICATION = "client.fault_application"
CHECKOUT = "client.fault_pool_checkout"
WORKERS = "client.fault_pool_workers"
# These fields are collected by the separately executed socket relay only.
RELAY = frozenset(("applicationFaults", "greetingFaults", "operations", "writeConnections",
                   "accepted", "rttPoll", "cancelledBeforeRetry", "overlap"))


def cases():
    for suite, index in recovery.CASES:
        if recovery.CASES[suite, index][1]:
            yield (suite, index), recovery.history(suite, index)
    for suite, index in recovery.LATER:
        yield (suite, index), recovery.later(suite, index)
    for suites, build in ((recovery.APPLICATION, recovery.application), (recovery.CHECKOUT, recovery.checkout),
                          (recovery.PAIRS, recovery.shutdown)):
        for suite in suites:
            yield (suite, 0), build(suite)
    yield (recovery.CANCEL_SUITE, 0), recovery.cancel()
    yield (recovery.QUEUE_SUITE, 0), recovery.queue()


CASES = {(recovery.ROOT + suite, index): plan for (suite, index), plan in cases()}


def profile(case):
    return server_faults.PROFILE if case.profile == "replica" else fail_points.PROFILE


def setting(plan):
    commands = [plan.intercept] if plan.intercept else ["hello", "isMaster"]
    if plan.checkout:
        commands = ["isMaster", "hello"]
    data = {"failCommands": commands, **dict(plan.action)}
    if not plan.cancel_check:
        data["appName"] = plan.application
    return {"configureFailPoint": "failCommand", "mode": "alwaysOn" if plan.checkout else {"times": plan.times},
            "data": data}


def options(plan):
    result = {"appName": plan.application, "directConnection": True}
    if not plan.intercept or plan.cancel_check or plan.after_insert and not plan.queued:
        result["heartbeatFrequencyMS"] = plan.heartbeat_ms
    if not plan.intercept and (not plan.checkout or plan.socket_ms):
        result["connectTimeoutMS"] = plan.connect_ms
    if plan.cancel_check:
        result["serverSelectionTimeoutMS"] = 5000
    if plan.socket_ms:
        result["socketTimeoutMS"] = plan.socket_ms
    if plan.checkout:
        result["serverMonitoringMode"] = "poll"
    if plan.queued:
        result["maxPoolSize"] = 1
    return result


def fixture(call, rule):
    require(call.command in ("create", "insert", "find"), "seed or readback")
    return replace(call, rules=(rule,), request={**call.request, "clientSlot": 1, "controlFixture": True})


def compile_program(suite, index):
    plan = CASES[suite, index]
    if plan.intercept:
        rule = WORKERS if plan.after_insert else APPLICATION
    elif plan.checkout:
        rule = CHECKOUT
    else:
        rule = ESTABLISHED if plan.after_insert else INITIAL
    seed, *pool, readback = plan.steps
    require(pool[0].request["api"] == "mongoc_client_pool_new_with_error"
            and pool[3].request["api"] == "mongoc_client_pool_pop"
            and pool[-1].request["api"] == "mongoc_client_pool_destroy", "recovery pool lifetime")
    pool = [replace(call, rules=(rule,)) for call in pool]
    pool[0] = replace(pool[0], request={**pool[0].request, "poolOptions": options(plan)})
    snapshot = pool[-2]
    require(snapshot.request["snapshotMonitor"] is True, "capture state before closing the pool")
    fields = {k: v for k, v in snapshot.expect.fields.items() if k not in RELAY}
    pool[-2] = replace(snapshot, expect=replace(snapshot.expect, fields=fields))
    actor = replace(server_faults.actor(), rules=(rule,))

    def control(cmd, count):
        return replace(server_faults.control(cmd, count, shared=False), rules=(CONTROL,))

    arm = control(setting(plan), Bind(server_faults.BASE, Kind.NONNEGATIVE))
    base = Ref(server_faults.BASE, Kind.NONNEGATIVE)
    count = Metric(base, plan.times)
    position = 0
    start = 0
    if plan.after_insert or plan.checkout:
        position = 2
        start = 4 if plan.checkout else 5
        require(plan.checkout or pool[4].command == "insert", "acknowledged write before installation")
    if suite == recovery.ROOT + recovery.UNLIMITED:
        # The wait starts after installation. The first write has already completed.
        first = pool[4]
        request, fields = dict(first.request), dict(first.expect.fields)
        wait, elapsed = request.pop("observeIntervalMS"), fields.pop("elapsedMS")
        pool[4] = replace(first, request=request, expect=replace(first.expect, fields=fields))
        arm = replace(arm, request={**arm.request, "observeIntervalMS": wait},
                      expect=replace(arm.expect, fields={**arm.expect.fields, "elapsedMS": elapsed}))
        count = OneOf(tuple(Metric(base, n) for n in range(1, plan.times + 1)))
    pool.insert(start, arm)
    steps = (actor, fixture(seed, rule), *pool, control(server_faults.OFF, count), fixture(readback, rule))
    return server_faults.Native("native-" + plan.name, steps, profile(plan), plan.retry_writes, plan.retry_reads,
                                suite, index, position, "setupClient")
