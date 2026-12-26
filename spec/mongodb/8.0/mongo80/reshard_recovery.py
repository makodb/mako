"""A failing donor and a primary change before the abort is cleaned up."""

from dataclasses import dataclass, replace

from . import placement, primary_catchup, redistribution, replica, routing, sessions, shard_fields, voters
from .terms import Bind, Contains, History, Kind, Number, OrderedDocument, fail, ok, require

SUITE = "reshard-recovery"
NAME = "voter_reshard_recovery"
DONOR = "reshardingDonorFailsBeforeObtainingTimestamp"
RECIPIENT = "removeRecipientDocFailpoint"
LOCAL = "localReshardingOperations."
WIRE = voters.WIRE


@dataclass(frozen=True)
class Controlled(voters.MemberStep):
    before: tuple[primary_catchup.Fixture, ...] = ()


def configure(name, enabled):
    require(name in (DONOR, RECIPIENT) and type(enabled) is bool, "private resharding controls")
    cmd = {"configureFailPoint": name, "mode": "alwaysOn" if enabled else "off", "$db": "admin"}
    return primary_catchup.Fixture("primary", cmd, ok())


def reached():
    cmd = {"waitForFailPoint": RECIPIENT, "timesEntered": 1, "maxTimeMS": 45000, "$db": "admin"}
    return primary_catchup.Fixture("primary", cmd, ok())


def before(step, *controls):
    return Controlled(**vars(step), before=controls)


def route(step):
    require(not step.on_member, "router command")
    return voters.MemberStep(**vars(step), via="router")


def bootstrap(*, active="recover.active"):
    require(active in ("recover.active", "isolation.route_active", "backup.ddl_shard"),
            "purpose of the sole config shard")
    first, *others = voters.bootstrap().steps
    cfg = {**first.request["replSetInitiate"], "configsvr": True}
    yield replace(first, request={"replSetInitiate": cfg, "$db": "admin"}, rules=(*first.rules, "recover.config"))
    for s in others:
        if s.command == "replSetGetConfig":
            fields = s.expect.fields["config"].fields
            s = replace(s, expect=ok(config=Contains({**fields, "configsvr": True})),
                        rules=(*s.rules, "recover.config"))
        yield s
    yield route(routing.hello())
    yield route(routing.listing(False))
    yield route(routing.admin("route.transition", {"transitionFromDedicatedConfigServer": 1}, ok()))
    item = Contains({"_id": routing.SHARD, "state": Number(1, True)})
    yield route(routing.admin(active, {"listShards": 1}, ok(shards=[item])))
    yield route(redistribution.toggle(False))


def find(rule, table, query, batch, *, via="router", projection=None, pending=None):
    body = {"find": table, "filter": query}
    if projection is not None:
        body["projection"] = projection
    ns = "config." + table
    return voters.MemberStep((*WIRE, rule), {**body, "$db": "config"}, placement.cursor(batch, ns),
                             pending=placement.cursor(pending, ns) if pending else None, via=via, fresh_client=True)


def failed(ns):
    abort = Contains({"code": Number(341, True)})
    state = Contains({"state": "done", "abortReason": abort})
    row = Contains({"ns": ns, "mutableState": state})
    return find("recover.failed", LOCAL + "recipient", {"ns": ns}, [row], via="primary")


def verify(p):
    yield find("recover.done", "reshardingOperations", {"ns": p.ns, "state": {"$ne": "quiesced"}}, [])
    row = Contains({"uuid": shard_fields.CURRENT, "key": OrderedDocument(placement.RANGE)},
                   ("reshardingFields", "allowMigrations"))
    yield find("recover.done", "collections", {"_id": p.ns}, [row],
               projection={"_id": 0, "uuid": 1, "key": 1, "reshardingFields": 1, "allowMigrations": 1})
    for local in ("donor", "recipient"):
        yield find("recover.local", LOCAL + local, {}, [], via="right",
                   pending=[Contains({"ns": p.ns})])
    offset = len(p.m.steps)
    shard_fields.list_id(p, p.c, shard_fields.CURRENT)
    p.m.issue({"find": p.c, "sort": {"_id": 1}})
    yield from map(route, p.m.steps[offset:])


def history():
    p = placement.Placement("recovery")
    p.shard()
    p.insert((1, 10), (2, 20), (3, 30))
    shard_fields.list_id(p, p.c, Bind(shard_fields.CURRENT.name, Kind.UUID))
    steps = [*bootstrap(), *map(route, p.m.steps)]
    steps.append(voters.MemberStep((*WIRE, "voter.freeze"), {"replSetFreeze": 180, "$db": "admin"},
                                   ok(), via="left"))
    # The failure occurs in a real operation. The fixture never writes to the config database.
    start = len(steps)
    steps.append(before(route(routing.identity()), configure(DONOR, True), configure(RECIPIENT, True)))
    steps.append(before(failed(p.ns), reached()))
    steps.append(voters.MemberStep((*WIRE, "recover.elect"),
                                   {"replSetStepDown": 120, "secondaryCatchUpPeriodSecs": 5,
                                    "force": False, "$db": "admin"}, ok()))
    for member in ("right", "primary", "left"):
        h = voters.hello(member, "right")
        steps.append(replace(h, rules=(*h.rules, "voter.successor"), pending=ok(isWritablePrimary=False),
                             fresh_client=True))
    steps.extend(replace(voters.status(r, "right"), fresh_client=True) for r in voters.ROLES)
    release = voters.MemberStep((*WIRE, "voter.release"), {"replSetFreeze": 0, "$db": "admin"}, ok(), via="left")
    steps.append(before(release, configure(RECIPIENT, False), configure(DONOR, False)))
    command = {**redistribution.command(p), "reshardingUUID": sessions.UNUSED}
    action = route(routing.admin("recover.abort", command, fail(1)))
    steps.append(replace(action, start_before=len(steps) - start))
    steps.extend(verify(p))
    steps.append(replace(action, rules=(*WIRE, "recover.retry")))
    steps.extend(verify(p))
    # Exercise the documented request after a real failed operation
    # and failover. The preceding checks establish automatic cleanup.
    steps.append(route(routing.admin("recover.manual", {"cleanupReshardCollection": p.ns}, ok())))
    steps.extend(verify(p))
    steps.append(route(redistribution.toggle(True)))
    return History(NAME, tuple(steps), replica.VOTERS)
