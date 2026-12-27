"""Same-version FCV parser checks and a private, acknowledged no-op shard sequence."""

from dataclasses import replace

from . import node_admin as node, owners, replica, routing
from .terms import Bind, Contains, History, Kind, Number, Ref, SourceReview, Timestamp, fail, ok

SUITE = "version-phases"
STAMP = Ref("changeTime", Kind.LOGICAL_TIME)
PHASES = ("start", "prepare", "complete")


def member(rule, command, expected):
    return owners.DataStep((*routing.WIRE, rule), {**command, "$db": "admin"}, expected)


def state(*, shard=True):
    doc = Contains({"version": node.VERSION}, ("previousVersion", "targetVersion"))
    command = member if shard else routing.admin
    return command("phases.stable", {"getParameter": 1, "featureCompatibilityVersion": 1},
                   ok(featureCompatibilityVersion=doc))


def sequence():
    db = "route_phased"
    _, assign = owners.assignment(db, owners.SHARD)
    # Establish a fresh config-server operation time after adding the shard.
    clock = routing.admin("phases.clock", {"hello": 1},
                          ok(isWritablePrimary=True, operationTime=Bind(STAMP.name, STAMP.kind)), member=True)
    steps = [assign, owners.primary_row(db, owners.SHARD), clock, state()]
    for phase in PHASES:
        cmd = {node.FCV: node.VERSION, "fromConfigServer": True, "phase": phase, "changeTimestamp": STAMP}
        steps.extend((member("phases.same", cmd, ok()), state()))
    return History("phases_initialized_shard", tuple(steps), replica.SHARDS)


def cases():
    yield "explicit", {"fromConfigServer": False}, ok()
    yield "phase_unknown", {"phase": "commit"}, fail(2)
    yield "phase_type", {"phase": 1}, fail(14)
    yield "timestamp", {"changeTimestamp": 1}, fail(14)
    yield "flag", {"fromConfigServer": {}}, fail(14)
    for phase in PHASES:
        request = {"fromConfigServer": True, "phase": phase, "changeTimestamp": Timestamp(1 << 32)}
        yield "unsharded_" + phase, request, Contains({"ok": Number(0), "code": Kind.POSITIVE, "errmsg": Kind.NONEMPTY})


def histories():
    yield sequence()
    for name, fields, expected in cases():
        request = {node.FCV: node.VERSION, "confirm": True, **fields}
        if name.startswith("unsharded"):
            step = replace(routing.admin("phases.noop", request, ok()),
                           review=SourceReview("phases.scope", expected))
        else:
            step = routing.admin("phases.input", request, expected)
        steps = [state(shard=False), step, state(shard=False)]
        if name == "unsharded_start":
            for field, value, code in (("phase", "commit", 2), ("phase", 1, 14),
                                       ("changeTimestamp", 1, 14), ("fromConfigServer", {}, 14)):
                steps.append(routing.admin("phases.input", {**request, field: value}, fail(code)))
                steps.append(state(shard=False))
        yield History("phases_" + name, tuple(steps), "replica")
