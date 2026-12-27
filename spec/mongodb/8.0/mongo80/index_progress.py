"""A registered but uncommitted index under the default three-voter quorum."""

from . import index_quorum as quorum, replica, voters
from .placement import cursor
from .terms import Bag, Bind, Contains, History, Kind, OneOf, Ref, fail, ok, require

SUITE = "index-progress"
COLL = "catalog_progress"
NS = voters.DB + "." + COLL
FIRST = {"name": "a_1", "key": {"a": 1}}
SECOND = {"name": "b_1", "key": {"b": 1}}
PRIMARY = {"name": "_id_", "key": {"_id": 1}}
ROWS = [{"_id": 1, "a": 2}, {"_id": 2, "a": 3}]


def pair(ready, building):
    # Both orders bind the same handle, exactly once. A bag predicate
    # does not permit new bindings while matching permutations.
    return OneOf(([ready, building], [building, ready]))


def listing(detail, *, ready=False, first=False):
    require(not (detail and first or ready and first), "first UUID observation is a pending build")
    primary = Contains(PRIMARY, ("spec", "buildUUID", "indexBuildInfo"))
    spec = Contains(FIRST, ("spec", "buildUUID", "indexBuildInfo"))
    if detail:
        primary = Contains({"spec": primary}, ("indexBuildInfo", "buildUUID"))
    if ready:
        other = Contains({"spec": spec}, ("indexBuildInfo", "buildUUID")) if detail else spec
        return cursor(Bag([primary, other]), NS)
    handle = Bind("build", Kind.UUID) if first else Ref("build", Kind.UUID)
    if detail:
        status = Contains({"buildUUID": handle, "method": "Hybrid", "opid": Kind.INTEGER,
                           "phase": Kind.NONNEGATIVE, "phaseStr": Kind.NONEMPTY, "resumable": True,
                           "replicationState": Contains({"state": Kind.NONEMPTY})})
        other = Contains({"spec": spec, "indexBuildInfo": status}, ("buildUUID",))
    else:
        other = Contains({"spec": spec, "buildUUID": handle}, ("indexBuildInfo",))
    return cursor(pair(primary, other), NS)


def history():
    steps = [voters.write(ROWS, collection=COLL)]
    steps.extend(voters.read(role, ROWS, [], collection=COLL) for role in voters.ROLES[1:])

    def add(rule, command, outcome, event=""):
        steps.append(voters.MemberStep((*voters.WIRE, "build." + rule), {**command, "$db": voters.DB},
                                       outcome, member_event=event))

    def inspect(detail, **options):
        choice = "includeIndexBuildInfo" if detail else "includeBuildUUIDs"
        add("inspect", {"listIndexes": COLL, choice: True}, listing(detail, **options))

    start = {"createIndexes": COLL, "indexes": [FIRST], "returnOnStart": True}
    scan = {"find": COLL, "filter": {}, "sort": {"_id": 1}, "hint": FIRST["name"]}
    build = quorum.Build((FIRST["name"],), voters=3)
    require(not build.ready(2) and build.ready(3), "third vote required for readiness")
    add("start", start, ok(commitQuorum=quorum.DEFAULT), "stop-left")
    inspect(False, first=True)
    inspect(True)
    add("visibility", scan, fail())
    add("start", start, ok(commitQuorum=quorum.DEFAULT))
    inspect(False)
    add("overlap", {**start, "indexes": [FIRST, SECOND]}, fail(285))
    inspect(True)
    add("join", {**start, "returnOnStart": False}, ok(commitQuorum=quorum.DEFAULT), "restart-left")
    inspect(False, ready=True)
    inspect(True, ready=True)
    add("visibility", scan, cursor(ROWS, NS))
    add("start", start, ok(commitQuorum=quorum.DEFAULT))
    inspect(True, ready=True)
    return History("quorum_return_on_start", tuple(steps), replica.VOTERS)
