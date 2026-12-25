"""Two application workers on one C pool client during a private replica failure."""

from dataclasses import replace

from . import monitor_recovery as recovery, retry_writes, server_faults, server_recovery, topology_events
from .client import Client
from .terms import Bind, Contains, Elements, Kind, Metric, Ref

READS = "retryable-reads/prose/pool"
WRITES = "retryable-writes/prose/pool"
SUITES = (READS, WRITES)
READ = "client.fault_retry_pool_read"
WRITE = "client.fault_retry_pool_write"
CONTROL = "client.fault_retry_pool_control"


def operation(c, read, prior, *, first):
    if not read:
        return recovery.retry_insert(c, 1 if first else 2, prior, retry=first, rule=WRITE)
    c.find({"_id": 1}, limit=1)
    step = recovery.pooled(c, READ)
    start, = step.expect.fields["events"]
    events = [retry_writes.attempt(start, bool(i), numbered=False, suffix="1" if first else "2")
              for i in range(2 if first else 1)]
    return replace(step, expect=replace(step.expect, fields={**step.expect.fields, "events": events}))


def history(read):
    rule = READ if read else WRITE
    suite = READS if read else WRITES
    c = Client("retry_wait_" + ("find" if read else "insert"))
    seed = recovery.prepare(c, [{"_id": 1}] if read else [])
    actor = replace(server_faults.actor(), rules=(CONTROL,))
    options = {"maxPoolSize": 1, "directConnection": True, "heartbeatFrequencyMS": 500}
    control = topology_events.control
    ready = {"descriptions": Elements({"type": Kind.NONEMPTY}, minimum=1, some={"type": "RSPrimary"})}
    setup = [control("new_with_error", rule, poolOptions=options), control("set_error_api", rule),
             control("set_apm_callbacks", rule, monitorRecovery=True),
             control("pop", rule, ready, waitFor="topology", count=2)]
    prior = []
    first = operation(c, read, prior, first=True)
    later = operation(c, read, prior, first=False)
    second = replace(later.expect, fields={k: v for k, v in later.expect.fields.items() if k != "logs"})
    pair = replace(first, rules=(rule,), request={**first.request, "queuedCalls": [later.request]},
                   expect=replace(first.expect, fields={**first.expect.fields, "checkoutStarts": 1,
                                                       "queuedResults": [second]}))
    data = {"failCommands": [first.command], "errorCode": 91, "blockConnection": True, "blockTimeMS": 1000}
    if not read:
        data["errorLabels"] = ["RetryableWriteError"]
    point = {"configureFailPoint": "failCommand", "mode": {"times": 1}, "data": data}
    count = Ref(server_faults.BASE, Kind.NONNEGATIVE)
    arm = server_faults.control(point, Bind(count.name, count.kind), shared=False)
    off = server_faults.control(server_faults.OFF, Metric(count, 1), shared=False)
    wait = {"descriptions": Elements({"type": Kind.NONEMPTY}, minimum=2, some={"type": "Unknown"})}
    steps = (actor, server_recovery.fixture(seed, CONTROL), *setup, replace(arm, rules=(CONTROL,)), pair,
             control("pop", rule, wait, waitFor="unknown", count=1),
             control("push", rule, {"unknownCount": 1}, snapshotMonitor=True),
             control("destroy", rule), replace(off, rules=(CONTROL,)),
             server_recovery.fixture(recovery.readback(c), CONTROL))
    return server_faults.Native("native-driver-" + c.name, steps, server_faults.PROFILE, not read, read,
                                suite, 1 if read else 2, 0, "setupClient")


def histories():
    yield history(True)
    yield history(False)


def selected(plan):
    return type(plan) is server_faults.Native and plan.suite in SUITES
