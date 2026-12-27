"""Administrative defaults by endpoint, exact rejection and recovery of the previous revision."""

from dataclasses import replace

from . import default_propagation, defaults, owners, replica, routed_txn
from .client import Call, ClientHistory
from .terms import Contains, History, Kind, Number, OneOf, Step, Timestamp, fail


SUITE = "default-admission"
WAIT = "defaults.refresh"
GET, SET = "getDefaultRWConcern", "setDefaultRWConcern"
PAIR = "defaults_routers"
PARTITION = "defaults_shards"
INVALID = "defaults_bad_setting"
STAMP = Timestamp(50 << 32 | 1)


def rejected(rule, command, code, *, field=None):
    result = OneOf(tuple(fail(c) for c in code)) if type(code) is tuple else fail(code)
    return Step((*defaults.WIRE, rule), {**command, "$db": "admin"}, result, invalid_type=field)


def unavailable(rule, code):
    yield rejected(rule, {GET: 1}, code)
    yield rejected(rule, {SET: 1, "defaultReadConcern": {"level": "local"}}, code)


def standalone():
    return History("defaults_standalone", tuple(unavailable("defaults.standalone", 51300)))


def bad_requests():
    yield rejected("defaults.type", {GET: 1, "inMemory": "true"}, 14, field="inMemory")
    for field in ("defaultReadConcern", "defaultWriteConcern"):
        yield rejected("defaults.type", {SET: 1, field: 1}, 14, field=field)
    yield rejected("defaults.option", {SET: 1}, 2)
    yield rejected("defaults.option", {SET: 1, "defaultWriteConcern": {"w": 0}}, 2)
    yield rejected("defaults.clear", {SET: 1, "defaultWriteConcern": {}}, 20)
    yield rejected("defaults.unknown", {SET: 1, "defaultReadConcern": {"level": "dummy"}}, (9, 2))
    for read in ({"level": "linearizable"}, {"level": "snapshot"},
                 {"level": "local", "afterClusterTime": STAMP},
                 {"level": "snapshot", "atClusterTime": STAMP},
                 {"level": "local", "afterOpTime": {"ts": STAMP, "t": 1}}):
        yield rejected("defaults.option", {SET: 1, "defaultReadConcern": read}, 2)


def invalid():
    d = default_propagation.Revisions("bad_setting")
    steps = [d.advance(read={"level": "majority"}, write={"w": 1, "wtimeout": 500})]
    views = d.snapshots()
    for step in bad_requests():
        steps.append(step)
        steps.extend(views.values())
    return History(INVALID, tuple(steps), "replica")


def clients():
    # The public simple-command API returns a reply and an error on
    # server rejection. No automatic read or write concern is attached.
    for plan in (standalone(), invalid()):
        calls = []
        for step in plan.steps:
            command = dict(step.request)
            db = command.pop("$db")
            req = {"api": "mongoc_client_command_simple", "database": db, "command": command}
            sent = dict(command)
            if plan.profile == "replica":
                sent["$readPreference"] = {"mode": "primaryPreferred"}
            absent = tuple(f for f in ("readConcern", "writeConcern", "$readPreference") if f not in sent)
            event = {"name": step.command, "database": db, "command": Contains(sent, absent)}
            success = type(step.expect) is Contains and step.expect.fields["ok"] == Number(1)
            result = {"events": [event], "success": success, "reply": step.expect}
            if not success:
                result["error"] = Kind.NONEMPTY
            calls.append(Call(("client.monitor", "client.default_reply"), step.command, req,
                              Contains(result, ("error",) if success else ())))
        yield ClientHistory("driver-" + plan.name, tuple(calls), plan.profile)


def refresh():
    """Alternate writers. Check the remote cache before a non-cache lookup."""
    d = default_propagation.Revisions("routers")
    steps = []
    views = d.snapshots()
    for second, level, w in ((False, "majority", 1), (True, "local", "majority")):
        setter = d.advance(read={"level": level}, write={"w": w, "wtimeout": 5000})
        steps.append(router(setter, second, "defaults.route_set"))
        old, views = views, d.snapshots()
        for view in views.values():
            steps.append(config(view))
        for other in (not second, second):
            # Give both routers a convergence check, including the one
            # that sent the update. Then require a stable second round.
            for cached, view in views.items():
                steps.append(router(view, other, WAIT, prior=old[cached].expect))
        for endpoint in (False, True):
            for view in views.values():
                steps.append(router(view, endpoint, "defaults.route_get"))
    return History(PAIR, tuple(steps), replica.ROUTERS)


def router(step, second, rule, *, prior=None):
    routed = replace(step, rules=(*step.rules, rule), pending=prior)
    return routed_txn.SecondRouter(**vars(routed)) if second else routed


def config(step):
    return replace(step, on_member=True, rules=(*step.rules, "defaults.config"))


def shards():
    d = default_propagation.Revisions("shards")
    update = d.advance(read={"level": "majority"}, write={"w": 1, "wtimeout": 5000})
    steps = [router(update, False, "defaults.route_set")]
    views = d.snapshots()
    for view in views.values():
        steps.append(config(view))
    for denied in unavailable("defaults.shard", 51301):
        steps.append(owners.DataStep(**vars(denied)))
        for view in views.values():
            steps.append(router(view, False, "defaults.route_get"))
    return History(PARTITION, tuple(steps), replica.SHARDS)
