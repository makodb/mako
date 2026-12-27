"""Release aggregation exchange on a private direct server with two bounded consumers."""

from dataclasses import replace

from .routing import admin
from .terms import Bind, BsonLimit, Contains, History, IfPresent, Kind, Long, OneOf, Ref, Step, fail, ok

SUITE = "exchange"
COLL = "records"
ROWS = [{"_id": i, "a": i} for i in range(6)]
LOW, HIGH = {"a": BsonLimit.MIN_KEY}, {"a": BsonLimit.MAX_KEY}
SINGLE = {"policy": "keyRange", "consumers": 1, "key": {"a": 1},
          "boundaries": [LOW, HIGH], "consumerIds": [0]}


def command(db, rule, cmd, response):
    return Step(("wire.frame", "wire.body", "exchange." + rule), {**cmd, "$db": db}, response)


def setup(db, rows=ROWS):
    version = {"minWireVersion": 0, "maxWireVersion": 7}
    yield admin("exchange.member", {"hello": 1, "internalClient": version}, ok(isWritablePrimary=True))
    yield command(db, "seed", {"insert": COLL, "documents": rows, "writeConcern": {}}, ok(n=len(rows)))


def request(spec, *, stages=None, size=0):
    return {"aggregate": COLL, "pipeline": stages or [], "cursor": {"batchSize": size},
            "exchange": spec, "readConcern": {}, "writeConcern": {}}


def more(ns, rows):
    return ok(cursor=Contains({"id": Long(0), "ns": ns, "nextBatch": rows}))


def consumers(label, policy, *, reverse=False, preserve=False):
    db = "exchange_" + label
    ns = db + "." + COLL
    spec = {"policy": policy, "consumers": 2, "bufferSize": 65536, "orderPreserving": preserve}
    if policy == "keyRange":
        spec.update(key={"a": 1}, boundaries=[LOW, {"a": 3}, HIGH],
                    consumerIds=[1, 0] if reverse else [0, 1])
    steps = list(setup(db))
    # The whole fixture fits in either buffer and can be drained sequentially.
    cmd = request(spec, stages=[{"$sort": {"_id": 1}}])
    opened = []
    for key in ("first", "second"):
        item = Contains({"id": Bind(key, Kind.LIVE_CURSOR, fresh=True), "ns": ns, "firstBatch": [],
                         "invalidated": IfPresent(False), "partialResultsReturned": IfPresent(False),
                         "type": IfPresent("results")},
                        ("atClusterTime", "metrics", "postBatchResumeToken", "$_wasStatementExecuted"))
        opened.append(Contains({"ok": True, "cursor": item}))
    expected = ok(cursors=opened)
    response = replace(expected, absent=(*expected.absent, "cursor", "vars", "type"))
    step = command(db, "open", cmd, response)
    steps.append(replace(step, rules=(*step.rules, "cursor.distributed")))
    for i, key in enumerate(("first", "second")):
        get = {"getMore": Ref(key, Kind.LIVE_CURSOR), "collection": COLL, "batchSize": 16}
        if policy == "roundrobin":
            # Either consumer can be first. Require the opposite turn at the next read.
            result = OneOf((more(ns, ROWS[i::2]), more(ns, ROWS[1 - i::2])), "alternating")
        elif policy == "broadcast":
            result = more(ns, ROWS)
        else:
            result = more(ns, ROWS[3:] if i != int(reverse) else ROWS[:3])
        steps.append(command(db, "route", get, result))
    return History(db, tuple(steps))


def maximum():
    db = "exchange_maximum"
    stages = [{"$project": {"a": {"$literal": BsonLimit.MAX_KEY}, "_id": 0}}]
    result = ok(cursor=Contains({"ns": db + "." + COLL, "id": Long(0), "firstBatch": [HIGH] * len(ROWS)}))
    step = command(db, "maximum", request(SINGLE, stages=stages, size=10), result)
    return History(db, (*setup(db), step))


def invalid():
    broadcast = {"policy": "broadcast", "consumers": 1}
    yield "none", {**broadcast, "consumers": 0}, 50901
    yield "many", {"policy": "roundrobin", "consumers": 101, "bufferSize": 1024}, 50950
    yield "buffer", {"policy": "roundrobin", "consumers": 4, "bufferSize": 200 * 1024 * 1024}, 50951
    for name, key, error in (("direction", {"a": 2}, 50896), ("hash", {"a": "nothash"}, 50895),
                             ("key_type", {"a": True}, 50897), ("empty", {"": 1}, 40352)):
        yield name, {**broadcast, "key": key}, error
    yield "descending", {**SINGLE, "boundaries": [HIGH, LOW]}, 50893
    yield "no_min", {**SINGLE, "boundaries": [{"a": 0}, HIGH]}, 50958
    yield "no_max", {**SINGLE, "boundaries": [LOW, {"a": 0}]}, 50959
    yield "length", {**SINGLE, "consumers": 2, "consumerIds": [0, 1]}, 50900
    yield "policy", {**SINGLE, "policy": "roundrobin"}, 50899
    yield "consumer", {**SINGLE, "consumerIds": [1]}, 50894
    yield "missing", {k: v for k, v in SINGLE.items() if k != "key"}, 50967


def field_types():
    from .declared_catalog import rejected
    opening, seed, control, *drain = consumers("types", "keyRange", preserve=True).steps
    steps = [opening, seed]
    for path in ["exchange", *("exchange." + key for key in control.request["exchange"])]:
        bad = rejected(control, path, "declaration.exchange")
        result = replace(bad.expect, absent=(*bad.expect.absent, "cursors"))
        steps.append(replace(bad, expect=result))
    return History("exchange_types", (*steps, control, *drain))


def histories():
    yield field_types()
    yield consumers("turns", "roundrobin")
    yield consumers("all", "broadcast")
    yield consumers("order", "keyRange")
    yield consumers("reverse", "keyRange", reverse=True)
    yield consumers("preserve", "keyRange", preserve=True)
    yield maximum()
    for name, spec, error in invalid():
        db = "exchange_invalid_" + name
        rejection = fail(error)
        rejection = replace(rejection, absent=("cursor", "cursors"))
        yield History(db, (*setup(db), command(db, "invalid", request(spec), rejection)))
