"""Stable snapshot positions and the ordinary single-cursor response envelope."""

from dataclasses import replace

from . import placement, replica
from .routing import WIRE, admin
from .terms import (Bag, Bind, Contains, History, IfPresent, Kind, LaterTime, Long, Ref, ShardResult, SourceReview,
                    Step, TimeFloor, fail, ok, require)


SUITE = "snapshot-cursors"
COLL = "records"
WC = {"w": "majority", "wtimeout": 15000}
SEED = Ref("written", Kind.LOGICAL_TIME)
POSITION = Ref("snapshot")
LIVE = Ref("continuation", Kind.LIVE_CURSOR)
ROWS = [{"_id": i} for i in range(10)]
UPDATED = [{**row, "changed": True} for row in ROWS]


def ordinary(fields):
    # Scalar cursors. No resumable scan, retryable write or opt-in metrics.
    flags = {"partialResultsReturned": IfPresent(False), "invalidated": IfPresent(False)}
    absent = ["metrics", "postBatchResumeToken", "$_wasStatementExecuted"]
    if "atClusterTime" not in fields:
        absent.append("atClusterTime")
    cursor = Contains({**fields, **flags}, tuple(absent))
    base = ok(cursor=cursor)
    return replace(base, absent=(*base.absent, "cursors", "type", "vars"))


def snapshot(op, profile, *, sharded=False):
    require(op in ("aggregate", "find") and profile in ("replica", replica.ROUTER), "snapshot cursor profile")
    require(not sharded or profile == replica.ROUTER, "sharded cursor needs a router")
    db = "snapshot_cursor_" + op + "_" + profile + ("_sharded" if sharded else "")
    ns = db + "." + COLL
    steps = []

    def issue(cmd, reply, *rules):
        steps.append(Step((*WIRE, *rules), {**cmd, "$db": db}, reply))

    def read(size, rows, stamp, *, at=None, live=False):
        req = ({"find": COLL, "sort": {"_id": 1}, "batchSize": size} if op == "find" else
               {"aggregate": COLL, "pipeline": [{"$sort": {"_id": 1}}], "cursor": {"batchSize": size}})
        req["readConcern"] = {"level": "snapshot", **({"atClusterTime": at} if at else {})}
        handle = Bind(LIVE.name, LIVE.kind) if live else Long(0)
        reply = ordinary({"id": handle, "ns": ns, "firstBatch": rows, "atClusterTime": stamp})
        issue(req, reply, "snapshot.batches", "cursor.ordinary")

    if profile == replica.ROUTER:
        steps.append(admin("snapshot.tracking", {"enableSharding": db}, ok()))
        if sharded:
            steps.append(admin("snapshot.tracking", {"shardCollection": ns, "key": {"_id": 1}}, ok()))
    issue({"insert": COLL, "documents": ROWS, "writeConcern": WC},
          ok(n=10, operationTime=Bind(SEED.name, SEED.kind)), "insert.batch", "snapshot.intervene")
    untracked = profile == replica.ROUTER and not sharded
    if profile == replica.ROUTER:
        cmd = {"find": "collections", "filter": {"_id": ns}, "projection": {"_id": 1}, "$db": "config"}
        entries = [{"_id": ns}] if sharded else []
        steps.append(Step((*WIRE, "snapshot.tracking"), cmd, placement.cursor(entries, "config.collections")))
    read(5, ROWS[:5], Bind(POSITION.name, TimeFloor(SEED)), live=True)
    statement = {"q": {}, "u": {"$set": {"changed": True}}, "multi": True}
    issue({"update": COLL, "updates": [statement], "writeConcern": WC},
          ok(n=10, nModified=10, operationTime=Bind("updated", LaterTime(POSITION))),
          "update.multi", "snapshot.intervene")
    if untracked:
        # The old time is usable before index DDL. Keep the cursor open.
        read(20, ROWS, SEED, at=SEED)
    spec = {"key": {"changed": 1}, "name": "changed_1"}
    report = ok(numIndexesBefore=1, numIndexesAfter=2)
    if sharded:
        report = ok(raw=ShardResult(replica.MEMBER, ok(numIndexesBefore=IfPresent(1), numIndexesAfter=IfPresent(2),
                                                     createdCollectionAutomatically=IfPresent(False))))
    issue({"createIndexes": COLL, "indexes": [spec], "writeConcern": WC}, report, "snapshot.intervene")
    result = ordinary({"id": Long(0), "ns": ns, "nextBatch": ROWS[5:], "atClusterTime": POSITION})
    issue({"getMore": LIVE, "collection": COLL}, result, "snapshot.batches", "cursor.ordinary")
    expected = Bag([Contains({"name": "_id_", "key": {"_id": 1}}), Contains(spec)])
    issue({"listIndexes": COLL, "cursor": {}}, placement.cursor(expected, ns), "snapshot.intervene")
    read(20, UPDATED, TimeFloor(Ref("updated")))
    if untracked:
        read(20, ROWS, SEED, at=SEED)
        past = steps.pop()
        review = SourceReview("snapshot.public_history", placement.cursor(ROWS, ns))
        steps.append(replace(past, rules=(*WIRE, "snapshot.conflicting_ddl"), expect=fail(246), review=review))
        read(20, UPDATED, TimeFloor(Ref("updated")))
    else:
        read(20, ROWS, SEED, at=SEED)
    return History(db, tuple(steps), profile)


def metadata():
    p = placement.Placement("cursor_shape")
    p.index()
    p.shard()
    p.insert((1, 9))
    for scope, name in ((p.db, p.c), (p.db, 1)):
        query = placement.consistency(p.ns, scope, name, checkIndexes=True, cursor={"batchSize": 2})
        reply = ordinary(query.expect.fields["cursor"].fields)
        p.m.steps.append(replace(query, rules=(*query.rules, "cursor.ordinary"), expect=reply))
    return p.finish()


def histories():
    for profile in ("replica", replica.ROUTER):
        for command in ("find", "aggregate"):
            yield snapshot(command, profile)
            if profile == replica.ROUTER:
                yield snapshot(command, profile, sharded=True)
    yield metadata()
