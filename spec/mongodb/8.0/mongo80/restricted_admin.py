"""No oplog entries and no real resharding recovery in this profile."""

from .client import ClientHistory
from .placement import Placement
from .routing import admin
from .secure import handshake, reader_with_row
from .terms import Contains, History, Kind, Number

APPLY = "applyOps"
CLEANUP = "cleanupReshardCollection"
DENIED = Contains({"ok": Number(0), "errmsg": Kind.NONEMPTY}, ("cursor",))


def requests(database):
    # The manual publishes no operation body. The generic command sentinel
    # deliberately supplies no entries and need not reach authorization.
    yield "restricted.apply", {APPLY: 1}
    yield "restricted.cleanup", {CLEANUP: f"{database}.reports"}


def anonymous():
    live, = handshake().steps
    steps = [live]
    for rule, request in requests("restricted"):
        steps.extend([admin(rule, request, DENIED), live])
    return History("restricted_no_role", tuple(steps), "secure")


def reader():
    a = reader_with_row()
    for _, command in requests(a.accounts.database):
        a.send("client.restricted_admin", "admin", command, DENIED, allowed=False)
        a.read()
    return ClientHistory("driver-restricted_reader", tuple(a.calls), profile="secure")


def malformed():
    p = Placement("malformed_cleanup")
    p.shard()
    p.insert((1, 5), (2, 10))
    p.distribution()
    # No failover. Omit the database entirely, preserving the valid catalog.
    p.m.steps.append(admin("restricted.namespace", {CLEANUP: p.c}, DENIED))
    p.distribution()
    p.m.issue({"find": p.c, "sort": {"_id": 1}})
    return p.finish()
