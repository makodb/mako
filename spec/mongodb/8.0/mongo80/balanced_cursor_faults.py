"""C cursor lifetimes on a private load balanced service after a failed command."""

from dataclasses import replace

from . import apm, balanced_cursors as b, lb_programs, replica, server_faults, stable_client
from .client import Call, event
from .terms import Bind, Contains, DifferentFrom, Kind, Long, Metric, Ref, fail, ok, require, same_pattern


CONTROL = "client.balance_control"
DROP = "client.balance_dropped"
REJECT = "client.balance_rejected"
RELEASE = "client.balance_release"
RECOVER = "client.balance_reconnect"
CASES = ("dropMore", "dropKill", "rejectMore")
ENTRIES = Ref("cursorFaults", Kind.NONNEGATIVE)


def control(name, *, off=False):
    require(name in CASES, "single-use cursor fault")
    command = lb_programs.operations()[name]["arguments"]["failPoint"]
    count = Metric(ENTRIES, 1) if off else Bind(ENTRIES.name, ENTRIES.kind)
    request = server_faults.disable(command) if off else command
    return replace(server_faults.control(request, count, shared=True), rules=(CONTROL,))


def failed(c, name):
    """No retry. Compare both public callbacks and the local next result."""
    lost = name != "rejectMore"
    if name == "dropKill":
        operation, index = 2, 0
        api, result = "mongoc_cursor_destroy", {}
        cmd = {"killCursors": c.collection, "cursors": [c.cursor]}
    else:
        operation, index = 1, 1
        api, result = "mongoc_cursor_next", {"advanced": False}
        cmd = {"getMore": c.cursor, "collection": c.collection, "batchSize": Long(c.size)}
    rule = DROP if lost else REJECT
    expect = Contains({"events": [event(cmd)], **result}, ("row", "error"))
    call = Call((rule, "client.monitor"), next(iter(cmd)), {"api": api}, expect)
    issue = {"domain": "other" if lost else "server", "code": Kind.POSITIVE if lost else 7, "message": Kind.NONEMPTY}
    c.calls.append(b.command(call, operation, {} if lost else fail(7), index, failure=Contains(issue)))
    if name == "dropKill":
        c.live = False
        return
    c.record("cursor_error", RELEASE, {"failed": True, "message": Kind.NONEMPTY})
    if lost:
        # The pinned socket is no longer available to send a kill.
        c.record("cursor_destroy", RELEASE, {})
        c.live = False
    else:
        # failCommand rejected getMore before dispatch. The cursor and
        # connection still exist for the driver's normal release path.
        c.abandon()


def recovery(c, *, lost):
    c.find({}, sort=c.order)
    cursor = {"ns": "contract." + c.collection, "id": Long(0), "firstBatch": c.rows}
    call = b.command(c.calls.pop(), 3, ok(cursor=Contains(cursor)))
    if lost:
        # This listener has just one backing router. Its service id is
        # stable across connections. The server connection id must change.
        connection = Ref("connection", Kind.POSITIVE)
        for cb in call.expect.fields["callbacks"]:
            key = "mongoc_apm_command_" + cb["phase"] + "_get_server_connection_id_int64"
            cb["calls"][key] = (Bind("afterLoss", DifferentFrom(connection))
                                if cb["phase"] == "started" else Ref("afterLoss"))
        call = replace(call, rules=tuple(RECOVER if r == b.PIN else r for r in call.rules))
    return call


def program(name):
    require(name in CASES, "published cursor error selection")
    c = b.Window("balanced_failure_" + name)
    c.insert([{"_id": i} for i in range(1, 4)], many=True)
    c.calls[0] = stable_client.annotate(c.calls[0], None)
    c.calls.append(control(name))
    setup = apm.start()
    setup[-1] = b.pinned(setup[-1], first=True)
    c.calls.extend(setup)
    c.open()
    c.batch(2)
    c.advance()
    if name != "dropKill":
        c.advance()
    failed(c, name)
    c.calls.append(recovery(c, lost=name != "rejectMore"))
    c.calls.append(apm.registration(apm.INSTALL, clear=True))
    c.calls.append(control(name, off=True))
    return replace(c.finish(), profile=replica.BALANCED)


def histories():
    return [program(name) for name in CASES]


def registered(plan):
    return any(plan.name == p.name and same_pattern(p, plan) for p in histories())
