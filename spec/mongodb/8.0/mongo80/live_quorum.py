"""A live index builder with one of three voting data members offline."""

from . import concern_options, replica
from .catalog_options import definition
from .index_quorum import Build, DEFAULT, MAJORITY, NAMES, command
from .placement import cursor
from .terms import Bag, Contains, History, Kind, Number, fail, ok, require
from .voters import DB, MemberStep, WIRE, read, write


def live(conflict=False):
    collection = "violated" if conflict else "lowered"
    ns = DB + "." + collection
    initial = [{"_id": 1, "x": 3, "y": -1}]
    extra = [{"_id": 2, "x": 3 if conflict else 4, "y": -2}]
    indexes = [definition("x", unique=True), definition("y")]
    original = Contains({"name": "_id_", "key": {"_id": 1}})
    empty = cursor(Bag([original]), ns)
    full = cursor(Bag([original, *map(Contains, indexes)]), ns)
    listing = {"listIndexes": collection, "cursor": {"batchSize": 10}}
    build = Build(NAMES, 3)
    voters_online = 2
    threshold = 2 if conflict else MAJORITY
    concern = {"w": "majority", "wtimeout": 8000}

    def step(rule, cmd, expect, **kw):
        return MemberStep((*WIRE, "quorum." + rule), {**cmd, "$db": DB}, expect, **kw)

    steps = [write(initial, collection=collection)]
    for member in ("left", "right"):
        steps.append(read(member, initial, [], collection=collection))

    # Dispatch the group on a second socket after the interruption,
    # before the first catalog read. Its reply belongs after the change.
    start = len(steps)
    require(not build.ready(voters_online), "a vote from the absent member is needed")
    steps.append(step("observe", listing, full, pending=empty, member_event="stop-left"))
    partial, changed = build.change(NAMES[:1], threshold)
    require(not changed and partial == build, "partial request cannot unblock the group")
    steps.append(step("partial", command(collection, NAMES[:1], threshold, "subset"), fail()))
    scan = {"find": collection, "filter": {}, "sort": {"_id": 1}}
    steps.append(step("unready", {**scan, "hint": NAMES[0]}, fail()))
    steps.append(step("concurrent", {"insert": collection, "documents": extra, "writeConcern": concern},
                      ok(n=Number(1, True))))
    updated, changed = build.change(NAMES, threshold)
    require(changed and updated.ready(voters_online), "two prepared members suffice after change")
    release = step("change", command(collection, NAMES, threshold, "release"), ok())
    steps.append(release if conflict else concern_options.majority(release))
    create = {"createIndexes": collection, "indexes": indexes, "commitQuorum": DEFAULT,
              "writeConcern": concern}
    duplicate = len({r["x"] for r in initial + extra}) < len(initial + extra)
    result = fail(11000) if duplicate else ok(numIndexesBefore=Number(1, True), numIndexesAfter=Number(3, True))
    steps.append(step("abort" if duplicate else "commit", create, result, start_before=len(steps) - start))
    steps.append(step("catalog", listing, empty if duplicate else full))
    if not duplicate:
        for name in NAMES:
            steps.append(step("ready", {**scan, "hint": name}, cursor(initial + extra, ns)))
        error = Contains({"code": Number(11000, True), "errmsg": Kind.NONEMPTY, "index": Number(0, True)})
        reply = Contains({"ok": Number(1), "n": Number(0, True), "writeErrors": [error]}, ("writeConcernError",))
        steps.append(step("unique", {"insert": collection, "documents": [{"_id": 3, "x": 3}]}, reply))
    steps.append(read("primary", initial + extra, collection=collection))
    steps.append(read("right", initial + extra, initial, collection=collection))
    return History("quorum_" + collection, tuple(steps), replica.VOTERS)


def histories():
    return [live(), live(True)]
