"""Three equal-priority voting data nodes. Election winners are unconstrained."""

from dataclasses import dataclass, replace

from . import replica
from .client import Client
from .placement import cursor
from .terms import Bag, ConfigReplyVersion, Contains, History, IfPresent, Kind, Number, OneOf, Ref, Step, Violation
from .terms import SourceReview, check, fail, ok, require


HOSTS = tuple(Ref("host" + str(i), Kind.STRING) for i in range(3))
ROLES = ("primary", "left", "right")
MEMBERS = {name: Ref(name, Kind.STRING) for name in ROLES}
MEMBER_IDS = {name: Ref(name + "Id", Kind.INTEGER) for name in ROLES}
NAME = replica.SET_NAME
DB = "voting"
COLL = "events"
WIRE = ("wire.frame", "wire.body")


@dataclass(frozen=True)
class MemberStep(Step):
    via: str = "primary"
    member_event: str = ""
    fresh_client: bool = False


def assignment(samples):
    """Return member indices by role after convergence, or None while electing."""
    require(len(samples) == 3, "one discovery observation per configured voter")
    leaders, followers = [], []
    for i, response in enumerate(samples):
        check(ok(), response, {})
        if type(response.get("isWritablePrimary")) is not bool:
            raise Violation("a voter must report its writability")
        if "setName" in response and response["setName"] != NAME:
            raise Violation("unexpected replica set in election")
        secondary = response.get("secondary", False)
        if type(secondary) is not bool or secondary and response["isWritablePrimary"]:
            raise Violation("inconsistent member role")
        if response["isWritablePrimary"]:
            leaders.append(i)
        elif secondary:
            followers.append(i)
    if len(leaders) > 1:
        raise Violation("multiple writable voters during a stable election")
    if len(leaders) != 1 or len(followers) != 2:
        return None
    # A newly elected primary can precede the heartbeat advertising its
    # address. Require the advertised address on the final snapshot.
    if any("primary" not in response for response in samples):
        return None
    return dict(zip(ROLES, leaders + followers))


def bindings(addresses, roles=None):
    require(len(addresses) == len(set(addresses)) == 3 and all(type(v) is str and v for v in addresses),
            "three distinct voter endpoints")
    env = {ref.name: address for ref, address in zip(HOSTS, addresses)}
    if roles is not None:
        require(set(roles) == set(ROLES) and all(type(i) is int for i in roles.values())
                and set(roles.values()) == {0, 1, 2}, "one role per voter")
        env.update({role: addresses[i] for role, i in roles.items()})
        env.update({MEMBER_IDS[role].name: i for role, i in roles.items()})
    return env


def hello(role, leader="primary"):
    primary = role == leader
    return MemberStep((*WIRE, "voter.roles"), {"hello": 1, "$db": "admin"},
                      ok(setName=NAME, isWritablePrimary=primary, secondary=not primary,
                         me=MEMBERS[role], primary=MEMBERS[leader], hosts=Bag(list(HOSTS))), via=role)


def member_state(role, state, *, source_fields=None):
    label = {1: "PRIMARY", 2: "SECONDARY", 3: "RECOVERING"}[state]
    local = {} if source_fields is None else {"_id": MEMBER_IDS[role], **source_fields}
    rows = []
    for name, address in MEMBERS.items():
        if name == role:
            rows.append(Contains({"name": address, "self": True, "state": state,
                                  "stateStr": label, **local}))
        else:
            # A peer's last heartbeat may lag its current state.
            rows.append(Contains({"name": address}, ("self",)))
    return ok(set=NAME, myState=state, members=Bag(rows), **(source_fields or {}))


def status(role, leader="primary"):
    return MemberStep((*WIRE, "voter.status"), {"replSetGetStatus": 1, "$db": "admin"},
                      member_state(role, 1 if role == leader else 2), via=role)


def bootstrap():
    config = {"_id": NAME, "members": [{"_id": i, "host": h} for i, h in enumerate(HOSTS)]}
    request = {"replSetInitiate": config, "$db": "admin"}
    first = MemberStep((*WIRE, "voter.initiate"), request, ok(), via="initiator")
    members = Bag([Contains({**m, "votes": 1}) for m in config["members"]])
    inventory = MemberStep((*WIRE, "voter.config"), {"replSetGetConfig": 1, "$db": "admin"},
                           ok(config=Contains({"_id": NAME, "members": members, "version": ConfigReplyVersion()})))
    return History(replica.VOTER_INIT, (first, *(hello(r) for r in ROLES), inventory,
                                      *(status(r) for r in ROLES)), replica.VOTERS)


def write(rows, *, via="primary", collection=COLL):
    cmd = {"insert": collection, "documents": rows, "writeConcern": {"w": 3, "wtimeout": 8000}, "$db": DB}
    return MemberStep((*WIRE, "voter.all"), cmd, ok(n=Number(len(rows), True)), via=via)


def read(role, rows, previous=None, *, leader="primary", collection=COLL):
    command = {"find": collection, "filter": {}, "sort": {"_id": 1}}
    if role != leader:
        command["$readPreference"] = {"mode": "secondary"}
    ns = DB + "." + collection
    return MemberStep((*WIRE, "voter.visible"), {**command, "$db": DB}, cursor(rows, ns),
                      pending=cursor(previous, ns) if previous is not None else None, via=role)


def replicated():
    rows = [{"_id": 1, "message": "three"}]
    steps = [write(rows), read("primary", rows)]
    for role in ROLES[1:]:
        steps.append(read(role, rows, []))
        cmd = {"insert": COLL, "documents": [{"_id": len(steps), "message": "forbidden"}], "$db": DB}
        steps.append(MemberStep((*WIRE, "voter.secondary"), cmd, fail(), via=role))
    steps.extend(read(r, rows) for r in ROLES)
    return History("voter_writes", tuple(steps), replica.VOTERS)


def client():
    c = Client("voter_discovery")
    c.insert([{"_id": 1, "n": 3}])
    c.update({"_id": 1}, {"$inc": {"n": 2}})
    c.find({}, sort={"_id": 1})
    calls = tuple(replace(call, rules=(*call.rules, "client.voters")) for call in c.calls)
    return replace(c.finish(), steps=calls, profile=replica.VOTERS)


def abort_idle():
    # A writable primary has already finished its transition. No
    # secondary is an elected primary completing catch-up either.
    steps = []
    for member in ROLES:
        cmd = {"replSetAbortPrimaryCatchUp": 1, "$db": "admin"}
        steps.append(MemberStep((*WIRE, "voter.idle"), cmd, fail(), via=member))
        steps.append(hello(member))
    return History("voter_idle", tuple(steps), replica.VOTERS)


def elect_right():
    """Keep the original slot names and transfer leadership to right."""
    steps = [
        MemberStep((*WIRE, "voter.freeze"), {"replSetFreeze": 180, "$db": "admin"}, ok(), via="left"),
        MemberStep((*WIRE, "voter.step_down"),
                   {"replSetStepDown": 120, "secondaryCatchUpPeriodSecs": 5, "force": False, "$db": "admin"},
                   ok()),
    ]
    for member in ("right", "primary", "left"):
        h = hello(member, "right")
        steps.append(replace(h, rules=(*h.rules, "voter.successor"), pending=ok(isWritablePrimary=False)))
    steps.extend(status(member, "right") for member in ROLES)
    steps.append(MemberStep((*WIRE, "voter.release"), {"replSetFreeze": 0, "$db": "admin"}, ok(), via="left"))
    return steps


def handoff():
    # All slot names refer to the original election, including after
    # stepdown. The old primary and left are temporarily ineligible.
    first, second = [{"_id": 1, "term": "before"}], [{"_id": 2, "term": "after"}]
    coll = "handoff"
    steps = [write(first, collection=coll)]
    for member in ROLES[1:]:
        steps.append(read(member, first, [], collection=coll))
    for catchup, code in ((20, 2), ("STR", 14)):
        request = {"replSetStepDown": 10, "secondaryCatchUpPeriodSecs": catchup, "$db": "admin"}
        steps.append(MemberStep((*WIRE, "voter.period"), request, fail(code),
                                invalid_type="secondaryCatchUpPeriodSecs" if code == 14 else None))
        steps.append(hello("primary"))
    steps.append(MemberStep((*WIRE, "voter.freeze_admin"), {"replSetFreeze": 180, "$db": DB}, fail(), via="left"))
    steps.extend(elect_right())
    steps.append(write(second, via="right", collection=coll))
    for member in ("right", "primary", "left"):
        previous = None if member == "right" else first
        steps.append(read(member, first + second, previous, leader="right", collection=coll))
    return History("voter_handoff", tuple(steps), replica.VOTERS)


def loss():
    """Interrupt only the left follower after it has applied a journaled write."""
    coll = "catchup"
    rows = [{"_id": i} for i in range(1, 5)]
    first = write(rows[:1], collection=coll)
    steps = [replace(first, request={**first.request, "writeConcern": {**first.request["writeConcern"], "j": True}},
                     rules=(*first.rules, "voter.journal"))]
    steps.extend(read(member, rows[:1], [], collection=coll) for member in ROLES[1:])

    majority = write(rows[1:2], collection=coll)
    majority_request = {**majority.request, "writeConcern": {"w": "majority", "wtimeout": 8000}}
    steps.append(replace(majority, rules=(*WIRE, "voter.majority"), request=majority_request,
                         member_event="stop-left"))
    steps.append(read("right", rows[:2], rows[:1], collection=coll))

    # The quorum is satisfiable in the configured set, but the third
    # acknowledgement cannot arrive before the caller's timeout.
    timed = write(rows[2:3], collection=coll)
    concern = {"w": 3, "wtimeout": 500}
    info = Contains({"w": Number(3, True), "wtimeout": Number(500, True),
                     "provenance": IfPresent("clientSupplied")})
    error = Contains({"code": Number(64, True), "errmsg": Kind.NONEMPTY,
                      "errInfo": Contains({"writeConcern": info})})
    accepted = Contains({"ok": Number(1), "n": Number(1, True), "writeConcernError": error}, ("writeErrors",))
    steps.append(replace(timed, request={**timed.request, "writeConcern": concern}, expect=accepted,
                         rules=(*WIRE, "voter.timeout")))
    steps.append(read("primary", rows[:3], collection=coll))
    steps.append(read("right", rows[:3], rows[:2], collection=coll))

    returning = hello("left")
    steps.append(replace(returning, rules=(*returning.rules, "voter.rejoin"), member_event="restart-left",
                         pending=ok(isWritablePrimary=False)))
    ns = DB + "." + coll
    prefix = OneOf((cursor(rows[:1], ns), cursor(rows[:2], ns)))
    catchup = read("left", rows[:3], collection=coll)
    steps.append(replace(catchup, rules=(*catchup.rules, "voter.catchup"), pending=prefix))
    steps.append(write(rows[3:], collection=coll))
    for member in ROLES:
        steps.append(read(member, rows, rows[:3] if member != "primary" else None, collection=coll))
    return History("voter_restart", tuple(steps), replica.VOTERS)


def maintenance():
    """Only emptiness of the task queue is externally required."""
    coll = "service_pause"
    rows = [{"_id": 1, "phase": "before"}, {"_id": 2, "phase": "during"}]
    before = read("left", rows[:1], collection=coll)
    denied = replace(before, expect=replace(fail(), absent=("cursor",)),
                     rules=(*WIRE, "voter.maintenance_read"))
    rejected = MemberStep((*WIRE, "voter.maintenance_admin"),
                          {"replSetMaintenance": True, "$db": DB}, fail(), via="left")
    steps = [write(rows[:1], collection=coll), read("left", rows[:1], [], collection=coll),
             read("right", rows[:1], [], collection=coll), rejected, status("left"), before]
    depth = 0

    def toggle(enable, *, new_client=False):
        nonlocal depth
        previous = 3 if depth else 2
        depth += 1 if enable else -1
        require(depth >= 0, "maintenance requires a queued task to remove")
        state = 3 if depth else 2
        steps.append(MemberStep((*WIRE, "voter.maintenance_queue"),
                                {"replSetMaintenance": enable, "$db": "admin"},
                                ok(), via="left", fresh_client=new_client))
        pending = member_state("left", previous) if previous != state else None
        steps.append(replace(status("left"), rules=(*WIRE, "voter.maintenance_state"),
                             expect=member_state("left", state), pending=pending))
        if depth:
            steps.append(denied)

    toggle(True)
    toggle(True)
    change = write(rows[1:], collection=coll)
    steps.append(replace(change, rules=(*change.rules, "voter.maintenance_sync")))
    steps.append(read("right", rows, rows[:1], collection=coll))
    toggle(False, new_client=True)
    toggle(False)
    restored = read("left", rows, rows[:1], collection=coll)
    steps.extend([hello("left"), replace(restored, rules=(*restored.rules, "voter.maintenance_sync")),
                  read("primary", rows, collection=coll)])
    return History("voter_maintenance", tuple(steps), replica.VOTERS)


def source_status(member, source):
    fields = {"syncSourceHost": MEMBERS[source] if source else "",
              "syncSourceId": MEMBER_IDS[source] if source else -1}
    return member_state(member, 1 if member == "primary" else 2, source_fields=fields)


def sync_rejection(role, target, code, rule):
    names = {72: "InvalidOptions", 74: "NodeNotFound", 95: "NotSecondary"}
    expect = fail(code)
    request = {"replSetSyncFrom": target, "$db": "admin"}
    fields = {**expect.fields, "codeName": names[code], "syncFromRequested": IfPresent(target)}
    # The coordinator's builder and the OP_MSG error are separate surfaces.
    # Check any echo against the request and score its presence independently.
    echo = SourceReview("upstream.primary_echo", Contains({"syncFromRequested": Kind.NONEMPTY}))
    return MemberStep((*WIRE, rule), request, replace(expect, fields=fields), via=role,
                      review=echo if role == "primary" else None)


def sync_received(role, target):
    require(role in ROLES[1:] and target in ROLES and role != target, "another configured member")
    prior = OneOf(tuple(MEMBERS[k] for k in ROLES if k != role))
    reply = ok(syncFromRequested=MEMBERS[target], prevSyncTarget=IfPresent(prior))
    return replace(reply, absent=(*reply.absent, "warning"))


def sync_primary():
    coll = "upstream"
    rows = [{"_id": 1}, {"_id": 2}]

    def select(target, *, db="admin"):
        if target == "left":
            rejected = sync_rejection("left", MEMBERS[target], 72, "upstream.self")
            return replace(rejected, rules=(*rejected.rules, "voter.sync_invalid"))
        allowed = target == "primary" and db == "admin"
        rule = "voter.sync_primary" if allowed else "voter.sync_invalid"
        rules = (*WIRE, rule, "upstream.reply") if allowed else (*WIRE, rule)
        return MemberStep(rules, {"replSetSyncFrom": MEMBERS[target], "$db": db},
                          sync_received("left", target) if allowed else fail(), via="left")

    primary = status("primary")
    primary = replace(primary, rules=(*primary.rules, "voter.sync_status"), expect=source_status("primary", None))
    secondary = status("left")
    secondary = replace(secondary, rules=(*secondary.rules, "voter.sync_status"),
                        expect=source_status("left", "primary"))
    interim = OneOf((source_status("left", "right"), source_status("left", None)))
    # Fetching the next oplog batch can trigger another source evaluation.
    # Both reads must settle on the requested peer. Never repeat selection.
    secondary = replace(secondary, pending=interim)
    steps = [write(rows[:1], collection=coll),
             *(read(member, rows[:1], [], collection=coll) for member in ROLES[1:]),
             primary, select("primary", db=DB), select("left"), read("left", rows[:1], collection=coll),
             select("primary"), secondary, write(rows[1:], collection=coll),
             read("left", rows, rows[:1], collection=coll), secondary, primary]
    return History("voter_sync_primary", tuple(steps), replica.VOTERS)


def wire():
    return [bootstrap(), replicated(), abort_idle(), handoff(), loss(), maintenance(), sync_primary()]
