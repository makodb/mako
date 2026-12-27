"""Agreement of cluster and prospective shard defaults at addShard."""

from dataclasses import dataclass, replace

from . import owners, replica, routing
from .terms import Contains, History, IfPresent, Kind, Number, ok, require


SUITE = "shard-admission"
MAJORITY = {"w": "majority"}
ONE = {"w": 1}
JOURNAL = {**MAJORITY, "j": True, "wtimeout": 0}
NO_JOURNAL = {**MAJORITY, "j": False, "wtimeout": 0}
CASES = {
    "implicit": (None, None, None),
    "inherited": (None, ONE, None),
    "equal": (ONE, ONE, None),
    "majority": (MAJORITY, MAJORITY, None),
    "no_global": (ONE, None, "cluster"),
    "different": (ONE, MAJORITY, "cluster"),
    "restore": (ONE, MAJORITY, "candidate"),
    "journal": (NO_JOURNAL, JOURNAL, "candidate"),
    "journal_cluster": (NO_JOURNAL, JOURNAL, "cluster"),
}


@dataclass(frozen=True)
class ChangeRole(owners.DataStep):
    """Reopen only the unregistered candidate before waiting for its primary."""
    to_shard: bool = True


def bootstrap():
    steps = (*routing.bootstrap().steps, *owners.primary())
    return History(replica.SETUPS[replica.CANDIDATE], steps, replica.CANDIDATE)


def concern(value):
    fields = dict(value)
    if type(value["w"]) is int:
        fields["w"] = Number(value["w"], True)
    fields["wtimeout"] = Number(0, True) if "wtimeout" in value else IfPresent(Number(0, True))
    return Contains(fields, () if "j" in value else ("j",))


def admin(data, rule, command, reply):
    step = routing.admin(rule, command, reply)
    return owners.DataStep(step.rules, step.request, step.expect) if data else step


def read(data, value):
    return admin(data, "admit.read", {"getDefaultRWConcern": 1},
                 ok(defaultWriteConcern=concern(value or MAJORITY),
                    defaultWriteConcernSource="global" if value else "implicit"))


def configure(data, value):
    if value:
        change = {"setDefaultRWConcern": 1, "defaultWriteConcern": value, "writeConcern": MAJORITY}
        yield admin(data, "admit.change", change, ok(defaultWriteConcern=concern(value)))
    yield read(data, value)


def reopen(to_shard):
    primary = owners.primary()[1]
    return ChangeRole((*primary.rules, "admit.role"), primary.request, primary.expect,
                      pending=primary.pending, to_shard=to_shard)


def greeting(shard, value):
    fields = {"isWritablePrimary": True, "setName": owners.SET, "hosts": [owners.HOST],
              "me": owners.HOST, "primary": owners.HOST}
    absent = ["configsvr"]
    if shard:
        fields["isImplicitDefaultMajorityWC"] = True
        if value:
            fields["cwwc"] = concern(value)
        else:
            absent.append("cwwc")
    else:
        absent.extend(("isImplicitDefaultMajorityWC", "cwwc"))
    reply = ok(**fields)
    return admin(True, "admit.hello" if shard else "admit.plain", {"hello": 1},
                 replace(reply, absent=(*reply.absent, *absent)))


def candidate(value, *, returning=False):
    if returning:
        yield reopen(False)
    yield from configure(True, value)
    yield greeting(False, value)
    yield reopen(True)
    yield greeting(True, value)
    yield owners.identity(False)


def program(name):
    local, cluster, fix = CASES[name]
    require((local is not None and local != cluster) == bool(fix), "admission conflict")
    steps = [*configure(False, cluster), *candidate(local)]
    add = {"addShard": owners.ADDRESS, "name": owners.SHARD}
    if fix:
        rejection = Contains({"ok": Number(0), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY})
        steps.extend((routing.admin("admit.conflict", add, rejection), routing.listing(),
                      owners.identity(False), read(False, cluster), greeting(True, local)))
        if fix == "cluster":
            cluster = local
            steps.extend(configure(False, cluster))
        else:
            steps.extend(candidate(cluster, returning=True))
    steps.extend((routing.admin("admit.register", add, ok()), owners.listing(), owners.identity(True),
                  read(False, cluster)))
    return History("admission_" + name, tuple(steps), replica.CANDIDATE)


def histories():
    return [bootstrap(), *(program(name) for name in CASES)]
