"""Release query statistics on an isolated, fully sampled mongod."""

from base64 import b64decode, b64encode
from dataclasses import replace
from hmac import digest

from . import hello_fields, query_stats
from .decimal128 import parse
from .placement import cursor
from .routing import WIRE, admin
from .terms import (Bag, Binary, Bind, Contains, DateInterval, History, Kind, Long, NamespaceIn, Number, OneOf,
                    Ref, SourceReview, Step, ok, require)


SUITE = "query-stats-live"
PROFILE = "sampled-queries"
LIMIT = "internalQueryStatsRateLimit"
RATE = "internalQueryStatsSampleRate"
COLL = "events"
POSITIVE_DATE = DateInterval(0, 2**63)
# Public, synthetic test key in the release query_stats_utils.js.
KEY_TEXT = "MjM0NTY3ODkxMDExMTIxMzE0MTUxNjE3MTgxOTIwMjE="
KEY = Binary(b64decode(KEY_TEXT), 8)
OPTIONS = {"transformIdentifiers": {"algorithm": "hmac-sha-256", "hmacKey": KEY}}
DOCS = [{"_id": i, "v": int(i >= 3)} for i in range(8)]


def token(name):
    return b64encode(digest(KEY.data, name.encode("utf-8"), "sha256")).decode("ascii")


def distribution(counts):
    require(counts and all(type(n) is int and n >= 0 for n in counts), "observed batch sizes")
    return Contains({"sum": Long(sum(counts)), "min": Long(min(counts)), "max": Long(max(counts)),
                     "sumOfSquares": parse(str(sum(n * n for n in counts)))})


def wire(db, rule, cmd, result):
    return Step((*WIRE, "statslive." + rule), {**cmd, "$db": db}, result)


def begin(db):
    client = {**hello_fields.BASE, "application": {"name": db}}
    intro = admin("statslive.configure", {"hello": 1, "client": client}, ok(isWritablePrimary=True))
    params = {LIMIT: 1, RATE: 1, "featureFlagQueryStats": 1}
    result = ok(**{LIMIT: Number(-1, True), RATE: Number(0), "featureFlagQueryStats": Contains({"value": True})})
    yield intro
    yield admin("statslive.configure", {"getParameter": 1, **params}, result)
    yield wire(db, "seed", {"insert": COLL, "documents": DOCS}, ok(n=len(DOCS)))


def stats(db, op, counts, *, transform=False):
    # Each history has its own application name and namespace. Never
    # rely on an empty global store or an order between partitions.
    name = token if transform else str
    ns = {"db": name(db), "coll": name(COLL)}
    match = {"key.queryShape.command": op, "key.client.application.name": db,
             "key.queryShape.cmdNs.db": ns["db"], "key.queryShape.cmdNs.coll": ns["coll"]}
    body = {"$queryStats": OPTIONS if transform else {}}
    query = query_stats.command(stages=[body, {"$match": match}])
    entries = []
    if counts:
        predicate = {name("v"): {"$eq": "?number"}}
        selectors = ({"filter": predicate} if op == "find" else
                     {"pipeline": [{"$sort": {name("v"): -1}}, {"$match": predicate}]})
        shape = Contains({"cmdNs": ns, "command": op, **selectors})
        client = Contains({"application": Contains({"name": db})})
        key = Contains({"queryShape": shape, "client": client, "collectionType": "collection"})
        metrics = Contains({"execCount": Long(len(counts)), "docsReturned": distribution(counts),
                            "lastExecutionMicros": Kind.COUNTER, "firstSeenTimestamp": POSITIVE_DATE,
                            "latestSeenTimestamp": POSITIVE_DATE})
        common = {"key": key, "keyHash": Kind.NONEMPTY, "queryShapeHash": Kind.NONEMPTY, "metrics": metrics}
        example = Contains({**common, "asOf": Kind.LOGICAL_TIME})
        entries.append(OneOf((example, Contains({**common, "asOf": POSITIVE_DATE}))))
    rule = "statslive.transform" if transform else "statslive.results"
    step = admin(rule, query, cursor(entries, NamespaceIn("admin")))
    if not counts:
        return step
    strict = SourceReview("statslive.timestamp", cursor([example], NamespaceIn("admin")))
    return replace(step, rules=(*step.rules, "statslive.clock"), review=strict)


def repeated(op):
    require(op in ("find", "aggregate"), "sampled operation")
    db = "stats_group_" + op
    steps = list(begin(db))
    counts = []
    steps.append(stats(db, op, counts))
    for value in (0, 1, 2):
        predicate = {"v": value}
        cmd = ({"find": COLL, "filter": predicate} if op == "find" else
               {"aggregate": COLL, "pipeline": [{"$sort": {"v": -1}}, {"$match": predicate}], "cursor": {}})
        rows = [r for r in DOCS if r["v"] == value]
        steps.append(wire(db, "queries", cmd, cursor(Bag(rows), db + "." + COLL)))
        counts.append(len(rows))
        steps.append(stats(db, op, counts))
    steps.append(stats(db, op, counts, transform=True))
    steps.append(stats(db, op, counts))
    return History(db, tuple(steps), PROFILE)


def partial(kill):
    db = "stats_cursor_" + ("kill" if kill else "exhaust")
    ns = db + "." + COLL
    steps = list(begin(db))
    rows = [row for row in DOCS if row["v"] == 1]
    handle = Ref("continuation", Kind.LIVE_CURSOR)
    cmd = {"find": COLL, "filter": {"v": 1}, "sort": {"_id": 1}, "batchSize": 1}
    opened = ok(cursor=Contains({"ns": ns, "id": Bind(handle.name, handle.kind), "firstBatch": rows[:1]}))
    steps.append(wire(db, "cursor", cmd, opened))
    steps.append(stats(db, "find", []))
    more = {"getMore": handle, "collection": COLL, "batchSize": 2}
    result = ok(cursor=Contains({"ns": ns, "id": handle, "nextBatch": rows[1:3]}))
    steps.append(wire(db, "cursor", more, result))
    steps.append(stats(db, "find", []))
    if kill:
        result = ok(cursorsKilled=[handle], cursorsAlive=[], cursorsNotFound=[], cursorsUnknown=[])
        steps.append(wire(db, "cursor", {"killCursors": COLL, "cursors": [handle]}, result))
    else:
        result = ok(cursor=Contains({"ns": ns, "id": Long(0), "nextBatch": rows[3:]}))
        steps.append(wire(db, "cursor", {**more, "batchSize": 10}, result))
    steps.append(stats(db, "find", [3 if kill else len(rows)]))
    return History(db, tuple(steps), PROFILE)


def histories():
    from . import query_logs

    yield repeated("find")
    yield repeated("aggregate")
    yield partial(False)
    yield partial(True)
    yield from query_logs.histories()
