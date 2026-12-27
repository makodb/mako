"""Node-local storage maintenance and observable preservation of logical data."""

from dataclasses import dataclass, replace

from . import replica, stable_client
from .catalog_options import base, definition, enumerate_indexes
from .client import Call, ClientHistory, simple_commands
from .histories import read_all
from .locks import admin
from .secure import Access, SHA256
from .terms import Contains, FreshPassword, Kind, OneOf, SourceReview, Step, fail, ok, require

WIRE = ("wire.frame", "wire.body")
THRESHOLD = 1000


def freed(dry=False):
    # The number of reclaimable blocks is storage-engine specific.
    field, other = ("estimatedBytesFreed", "bytesFreed") if dry else ("bytesFreed", "estimatedBytesFreed")
    reply = ok(**{field: Kind.NONNEGATIVE})
    return replace(reply, absent=(*reply.absent, other))


def indexed(name, profile="standalone"):
    m = base("maintenance_" + name, profile)
    m.issue({"createIndexes": m.collection, "indexes": [
        definition("x", unique=True), definition("y", hidden=True)]})
    enumerate_indexes(m, 10)
    return m


def observe(m, *, constraint=True):
    enumerate_indexes(m, 10)
    if constraint:
        m.issue({"insert": m.collection, "documents": [{"_id": 99, "x": 1}]})
    read_all(m)


def compact(m, **opts):
    require(not set(opts) - {"dryRun", "force", "freeSpaceTargetMB", "comment"}
            and all(type(opts.get(k, False)) is bool for k in ("dryRun", "force"))
            and type(opts.get("freeSpaceTargetMB", 20)) is int and opts.get("freeSpaceTargetMB", 20) > 0,
            "valid compaction options")
    dry = opts.get("dryRun", False)
    key, reply = ("maint.estimate" if dry else "maint.compact"), freed(dry)
    if m.profile == "replica":
        key, reply = "maint.primary", reply if opts.get("force") else fail()
    m.steps.append(Step((*WIRE, key), {"compact": m.collection, **opts, "$db": m.database}, reply))


def reindex(m):
    local = m.profile == "standalone"
    m.steps.append(Step((*WIRE, "maint.rebuild" if local else "maint.local"),
                        {"reIndex": m.collection, "$db": m.database}, ok() if local else fail()))


def foreground(name="foreground", *, driver=False):
    m = indexed(name)
    compact(m, dryRun=True, force=False, freeSpaceTargetMB=THRESHOLD, comment={"task": "estimate"})
    observe(m, constraint=False)
    compact(m)
    observe(m, constraint=not driver)
    compact(m, dryRun=False, freeSpaceTargetMB=THRESHOLD, comment=["manual", 1])
    reindex(m)
    observe(m, constraint=not driver)
    return m.finish()


def topology(profile):
    require(profile in ("replica", replica.ROUTER), "one primary or one router")
    # The single config shard is a replica. Model its unsharded collection
    # locally, then impose the router's command admission rules.
    m = indexed(profile, "replica")
    reindex(m)
    if profile == replica.ROUTER:
        for force in (False, True):
            cmd = {"compact": m.collection, "force": force, "$db": m.database}
            m.steps.append(Step((*WIRE, "maint.router"), cmd, fail()))
        m.steps.append(admin("maint.router", {"autoCompact": True}, fail()))
    else:
        compact(m)
        compact(m, force=False)
        compact(m, force=True)
    observe(m)
    return replace(m.finish(), profile=profile)


class Background:
    """A continuous run remains active until a stop or a process restart."""

    def __init__(self, name, *, driver=False):
        self.model = indexed(name)
        self.active = False
        # Simple C calls separately require success on each first attempt.
        self.transition = None if driver else fail(314)

    def start(self, *, target=THRESHOLD, once=False):
        require(type(once) is bool and type(target) is int and target > 0, "valid background options")
        request = {"autoCompact": True, "freeSpaceTargetMB": target, "runOnce": once}
        if self.active:
            step = admin("maint.busy", request, fail())
        else:
            step = admin("maint.once" if once else "maint.start", request, ok())
            if not once and self.model.steps and "maint.stop" in self.model.steps[-1].rules:
                step = replace(step, rules=(*step.rules, "maint.restart"), pending=self.transition)
            self.active = not once
        self.model.steps.append(step)

    def stop(self):
        require(self.active, "running continuous compaction")
        step = admin("maint.stop", {"autoCompact": False}, ok())
        if "maint.start" in self.model.steps[-1].rules:
            step = replace(step, rules=(*step.rules, "maint.immediate_stop"), pending=self.transition)
        self.model.steps.append(step)
        self.active = False

    def reopen(self):
        require(self.active, "restart while enabled")
        m = self.model
        m.issue({"fsync": 1, "lock": False})
        m.issue({"find": m.collection, "sort": {"_id": 1}}, reopen_before=True)
        self.active = False
        self.start()
        step = m.steps[-1]
        m.steps[-1] = replace(step, rules=(*step.rules, "maint.reset"))

    def finish(self):
        require(not self.active, "stop continuous compaction")
        return self.model.finish()


def background(*, reopen=False, driver=False, retry=False):
    require(not retry or driver and not reopen, "one standalone client for explicit repetitions")
    label = "automatic_retry_c" if retry else "automatic_c" if driver else "automatic"
    b = Background("recover" if reopen else label, driver=driver)
    m = b.model
    if reopen:
        compact(m)
        reindex(m)
    b.start()
    if not driver:
        b.start(target=THRESHOLD + 1)
    m.issue({"insert": m.collection, "documents": [{"_id": 8, "x": 8, "y": 3}]})
    read_all(m)
    if reopen:
        b.reopen()
    b.stop()
    b.start(target=THRESHOLD + 2)
    b.stop()
    observe(m, constraint=not driver)
    return b.finish()


def unchanged_options():
    b = Background("same_options")
    b.start()
    b.start()
    step = b.model.steps[-1]
    b.model.steps[-1] = replace(step, rules=(*WIRE, "maint.continuous"),
                                expect=OneOf((ok(), fail(314))), review=SourceReview("maint.same", fail()))
    b.start(target=THRESHOLD + 1)
    b.stop()
    b.start(target=THRESHOLD + 1)
    b.stop()
    observe(b.model)
    return b.finish()


def histories():
    yield foreground()
    yield topology("replica")
    yield topology(replica.ROUTER)
    yield background()
    yield unchanged_options()
    b = Background("once")
    b.start(once=True)
    # Completion is asynchronous. Do not assert the moment of return to idle.
    observe(b.model)
    yield b.finish()


def clients():
    yield simple_commands("maintenance_local", "client.maintenance",
                          foreground("foreground_c", driver=True).steps)
    yield simple_commands("maintenance_auto", "client.maintenance", background(driver=True).steps)


RETRY = "driver-maintenance_retry"
REPEAT = "client.maintenance_retry"
CONTROL = "client.fault_compaction"
CONTROL_SUITE = "maintenance/autoCompact"


@dataclass(frozen=True)
class Transition(Call):
    """One application action with a bounded number of identical simple calls."""
    busy: Contains
    retries: int = 10
    pause_ms: int = 1
    injected: int = 0


def busy_reply(call):
    require(call.command == "autoCompact" and call.request["api"] == "mongoc_client_command_simple",
            "only repeat an automatic compaction request")
    return Contains({"events": call.expect.fields["events"], "success": False,
                     "reply": fail(314), "error": Kind.NONEMPTY})


def retrying():
    raw = background(driver=True, retry=True)
    simple = simple_commands("maintenance_retry", "client.maintenance", raw.steps)
    calls = []
    for step, call in zip(raw.steps, simple.steps, strict=True):
        call = stable_client.annotate(call, None)
        if {"maint.restart", "maint.immediate_stop"}.intersection(step.rules):
            call = Transition((*call.rules, REPEAT), call.command, call.request, call.expect, busy_reply(call))
        calls.append(call)
    return replace(simple, steps=tuple(calls))


def controlled():
    """Private application controls, independent of the unified test inventory."""
    from . import server_faults

    plan = retrying()
    for index, (start, count) in enumerate(((7, 2), (8, 10))):
        call = plan.steps[start]
        require(type(call) is Transition and call.request["command"]["autoCompact"] is (index == 0)
                and count <= call.retries, "controlled restart or immediate stop")
        point = {"configureFailPoint": "failCommand", "mode": {"times": count},
                 "data": {"failCommands": ["autoCompact"], "errorCode": 314}}
        steps = list(plan.steps)
        steps[start] = replace(call, rules=(*call.rules, CONTROL), injected=count)
        application = replace(plan, name=RETRY + "_" + str(index), steps=tuple(steps))
        yield server_faults.with_control(application, CONTROL_SUITE, index, start, point, start, start + 1,
                                         count, shared=True, owner="client")


def permissions():
    a = Access()
    a.bootstrap()
    db, coll = "catalog_compact", "records"
    resource = {"db": db, "collection": coll}
    for name, target, action in (("seed", resource, "insert"), ("local", resource, "compact"),
                                 ("build", resource, "reIndex"), ("host", {"cluster": True}, "compact")):
        grants = [{"resource": target, "actions": [action]}]
        a.send("client.maint_role", "admin", {"createRole": name, "roles": [], "privileges": grants}, ok())
        a.send("client.maint_role", "admin", {"createUser": name, "pwd": FreshPassword(),
               "mechanisms": [SHA256], "roles": [name]}, ok())

    for name in ("seed", "local", "build", "host"):
        a.login("admin", name)
        auth = {"authenticatedUsers": [{"user": name, "db": "admin"}],
                "authenticatedUserRoles": [{"role": name, "db": "admin"}]}
        a.send("client.secure_identity", "admin", {"connectionStatus": 1}, ok(authInfo=Contains(auth)))
        if name == "seed":
            a.send("client.maint_role", db, {"insert": coll, "documents": [{"_id": 1}]}, ok())
        for principal, database, request, expected in (
            ("local", db, {"compact": coll, "dryRun": True}, freed(True)),
            ("build", db, {"reIndex": coll}, ok()),
            ("host", "admin", {"autoCompact": True, "runOnce": True, "freeSpaceTargetMB": THRESHOLD}, ok()),
        ):
            allowed = name == principal
            a.send("client.maint_access", database, request, expected if allowed else fail(13), allowed=allowed)
    return ClientHistory("driver-maintenance_actions", tuple(a.calls), profile="secure")
