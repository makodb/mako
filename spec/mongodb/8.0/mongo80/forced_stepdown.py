"""The same one-voter process and one client socket across a forced stepdown."""

from dataclasses import replace

from . import replica, streams
from .placement import cursor
from .terms import Bind, Contains, Increment, Kind, LaterElection, OneOf, Ref, Step, fail, ok, require


SUITE = "forced-stepdown"
SECONDS = 120
PROCESS = Ref("electionProcess", Kind.OBJECT_ID)
CONNECTION = Ref("electionSocket", Kind.POSITIVE)
COUNTER = Ref("electionCounter", Kind.COUNTER)
ELECTION = Ref("originalElection", Kind.OBJECT_ID)
WIRE = ("wire.frame", "wire.body")


def admin(rule, request, expect, *, pending=None):
    return Step((*WIRE, rule), {**request, "$db": "admin"}, expect, pending=pending)


def greeting(increase):
    """Observe the stable endpoints of stepdown and the permitted step-up phases."""
    require(type(increase) is int and increase in (0, 2, 3, 4, 5), "covered election phase")

    def identity(ref):
        return Bind(ref.name, ref.kind) if increase == 0 else ref

    counter = Increment(COUNTER, increase) if increase else identity(COUNTER)
    data = {"setName": replica.SET_NAME, "me": replica.MEMBER, "hosts": [replica.MEMBER],
            "isWritablePrimary": increase in (0, 5), "secondary": increase not in (0, 5),
            "connectionId": identity(CONNECTION),
            "topologyVersion": Contains({"processId": identity(PROCESS), "counter": counter})}
    if increase != 2:
        data["primary"] = replica.MEMBER
    if increase in (0, 5):
        data["electionId"] = LaterElection(ELECTION) if increase else identity(ELECTION)
    base = ok(**data)
    # Drain mode advertises a primary address even though it is not writable.
    return replace(base, absent=(*base.absent, "primary", "electionId")) if increase == 2 else base


def status(primary):
    state, label = (1, "PRIMARY") if primary else (2, "SECONDARY")
    member = Contains({"_id": 0, "name": replica.MEMBER, "self": True, "state": state, "stateStr": label})
    return admin("force.state", {"replSetGetStatus": 1},
                 ok(set=replica.SET_NAME, myState=state, members=[member]))


def begin(explicit):
    yield admin("force.primary_freeze", {"replSetFreeze": 60}, fail(95))
    yield admin("force.hello", {"hello": 1}, greeting(0))
    down = {"replSetStepDown": SECONDS, "force": True}
    if explicit:
        down["secondaryCatchUpPeriodSecs"] = 0
    yield admin("force.down", down, ok())
    yield admin("force.socket", {"ping": 1}, ok())
    yield admin("force.hello", {"hello": 1}, greeting(2))
    yield status(False)


def elect():
    yield admin("force.release", {"replSetFreeze": 0}, ok())
    yield admin("force.return", {"hello": 1}, greeting(5),
                pending=OneOf(tuple(greeting(k) for k in (2, 3, 4))))
    yield status(True)


def blocked(s):
    base = {"find": s.collection, "sort": {"_id": 1}}
    bad = {"insert": s.collection, "documents": [{"_id": 99}]}
    for cmd, code in ((bad, 10107), (base, 13435)):
        state = Contains({"processId": PROCESS, "counter": Increment(COUNTER, 2)})
        denied = Contains({**fail(code).fields, "topologyVersion": state})
        yield Step((*WIRE, "force.refusal"), {**cmd, "$db": s.database}, denied)
    data = [{"_id": 0}, {"_id": 1}]
    request = {**base, "$readPreference": {"mode": "secondary"}, "$db": s.database}
    yield Step((*WIRE, "force.read"), request, cursor(data, s.ns))


def history(mode):
    require(mode in ("state", "first", "between"), "verified cursor boundaries")
    stream = mode != "state"
    s = streams.Stream("forced_" + mode, database="forced")
    steps = s.model.steps
    if stream:
        s.open()
    s.write("insert", 1, {})
    if mode == "between":
        s.next()
        s.write("insert", 2, {})
    steps.extend(begin(explicit=not stream))
    if stream:
        s.next()
        steps[-1] = replace(steps[-1], rules=(*steps[-1].rules, "force.event"))
    else:
        steps.extend(blocked(s))
    steps.extend(elect())
    s.write("insert", 3, {})
    if stream:
        s.next()
        steps[-1] = replace(steps[-1], rules=(*steps[-1].rules, "force.event"))
        s.empty()
        s.close()
    return s.finish()


def histories():
    return [history(mode) for mode in ("state", "first", "between")]
