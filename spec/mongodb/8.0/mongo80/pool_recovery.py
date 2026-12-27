"""Supplement SDAM recovery schedules with public, client-scoped pool clear counts."""

from dataclasses import replace

from . import monitor_recovery as monitor, server_faults, server_recovery
from .pool_events import Check, Program
from .terms import Bind, ElapsedMillis, Kind, Metric, OneOf, Ref, ok, require


STREAM = "client.pool_stream"
CHECK = "client.fault_pool_monitor"
LEGACY = "client.fault_pool_integration"
PAIR = "client.fault_pool_pair"
WRITE = "client.fault_pool_write"
RULES = (STREAM, CHECK, PAIR, WRITE)
QUIET = (monitor.TIMEOUT, 2)
# Operation numbers are zero-based. The wait is a lower bound, the
# optional post-recovery assertion is exact.
SITES = {QUIET: (None, 5), (monitor.UNLIMITED, 0): (None, 6),
         (monitor.COMMAND, 1): (4, 7), (monitor.NETWORK, 1): (4, None),
         (monitor.TIMEOUT, 1): (4, None), (monitor.CANCEL_SUITE, 0): (5, 8),
         (monitor.QUEUE_SUITE, 0): (17, 20), **{(s, 0): (9, 12) for s in monitor.PAIRS}}


def source(suite, index):
    require(type(index) is int and (suite, index) in SITES, "published recovery count")
    if (suite, index) == QUIET:
        return monitor.history(suite, index)
    return server_recovery.CASES[monitor.ROOT + suite, index]


def compile_program(suite, index):
    primary = source(suite, index)
    wait, final = SITES[suite, index]
    first, last = primary.steps[5], primary.steps[-1]
    batch = not primary.intercept
    field = "documents" if batch else "document"
    writes = [s.request[field] for s in primary.steps if s.command == "insert"]
    options = server_recovery.options(primary)
    del options["directConnection"]
    options["appname"] = options.pop("appName")
    options["retryWrites"] = primary.retry_writes
    if primary.intercept == "find":
        options["retryReads"] = primary.retry_reads
    req = {"database": monitor.DATABASE, "collection": suite, "options": options,
           "before": writes[0], "after": writes[-1], "finalSnapshot": final is not None}
    expect = {"before": True, "after": True, "outcome": last.expect.fields["rows"]}
    if wait is None:
        req["intervalMS"] = first.request["observeIntervalMS"]
        expect["elapsedMS"] = ElapsedMillis(req["intervalMS"])
    else:
        expect["unknown"] = True
        expect["waitCount"] = Kind.POSITIVE
    if final is not None:
        expect["finalCount"] = int(wait is not None)

    profile, rule = "standalone", STREAM
    if primary.times:
        profile = server_recovery.profile(primary)
        req.update(install=server_recovery.setting(primary), off=server_faults.OFF)
        baseline = Ref("poolEntries", Kind.NONNEGATIVE)
        count = Metric(baseline, primary.times)
        if suite == monitor.UNLIMITED:
            count = OneOf(tuple(Metric(baseline, i) for i in range(1, primary.times + 1)))
        expect.update(install=ok(count=Bind(baseline.name, baseline.kind)), off=ok(count=count))
        rule = CHECK
    if primary.intercept:
        pair = primary.steps[6].request
        if suite in monitor.PAIRS:
            rule = PAIR
            arg = "filter" if primary.intercept == "find" else "document"
            req["workers"] = [{arg: call[arg]} for call in (pair, pair["pairedCall"])]
            expect["workers"] = [91, 91]
        else:
            rule = WRITE
            calls = [pair, *pair.get("queuedCalls", [])]
            req["workers"] = [{"document": call["document"]} for call in calls]
            expect["workers"] = [call["document"]["_id"] for call in calls]
    step = Check(primary.intercept or "insert", req, (rule,), expect)
    return Program(f"pool-recovery-{suite}-{index}", (step,), profile, monitor.ROOT + suite, index)


def integration_timeout():
    """The earlier test asserts one final pool clear after two interrupted greetings."""
    primary = monitor.integration(monitor.TIMEOUT, 1)
    source = compile_program(monitor.TIMEOUT, 1)
    step, = source.steps
    install = server_recovery.setting(primary)
    request = {**step.request, "install": install, "finalSnapshot": True,
               "observeUnknownCount": True, "collection": "integration-hello-timeout"}
    base = Ref("poolEntries", Kind.NONNEGATIVE)
    expect = {**step.expect, "off": ok(count=Metric(base, primary.times)), "finalCount": 1, "finalUnknown": 1}
    check = replace(step, request=request, expect=expect, rules=(LEGACY,))
    return replace(source, name="pool-integration-hello-timeout-1", steps=(check,),
                   suite="server_discovery_and_monitoring/integration/hello-timeout")


def streaming():
    return compile_program(*QUIET)


def installed():
    return [compile_program(*key) for key in SITES if key != QUIET]
