"""A strict exchange producer and the external-client restriction on aggregate."""

from dataclasses import replace

from . import api_strict_fields as api, exchange, operator_trials, placement
from .terms import Bag, History, SourceReview, ok


SUITE = "stable-exchange-options"
PREFIX = "api_stable_exchange_"
EXTERNAL = "api.exchange_external"
FIRST = "api.exchange_precedence"
CLIENT_FIRST = "client.exchange_precedence"
INTERNAL = "api.exchange_internal"
EXCLUDED = "api.exchange_unstable"
CLIENT = "client.stable_exchange"
COLL, ROWS = exchange.COLL, exchange.ROWS


def rejection(codes):
    base = operator_trials.failure(codes)
    return replace(base, absent=(*base.absent, "cursors"))


def range_request(extended):
    stage = {"$project": {"a": {"$literal": exchange.BsonLimit.MAX_KEY}, "_id": 0}}
    spec = dict(exchange.SINGLE)
    if extended:
        spec.update(bufferSize=65536, orderPreserving=False)
    return exchange.request(spec, stages=[stage], size=10)


def producer(extended):
    db = PREFIX + ("extended" if extended else "range")
    steps = list(exchange.setup(db))
    query = range_request(extended)
    reply = placement.cursor([exchange.HIGH] * len(ROWS), db + "." + COLL)
    reply = replace(reply, absent=(*reply.absent, "cursors"))
    # The declaration says stable. Its response comment says unstable.
    # One consumer completes without a dependent continuation either way.
    review = SourceReview(EXCLUDED, rejection(323))
    steps.append(api.command(INTERNAL, db, query, reply, review))
    steps.append(exchange.command(db, "maximum", query, reply))
    return History(db, tuple(steps))


def external(concern, *, driver):
    label = PREFIX + ("majority" if concern else "ordinary")
    db = ("c_" if driver else "w_") + label
    seed = api.command(EXTERNAL, db, {"insert": COLL, "documents": ROWS}, ok(n=len(ROWS)))
    cmd = {"aggregate": COLL, "pipeline": [{"$project": {"_id": 0}}], "cursor": {}}
    if concern:
        cmd["writeConcern"] = {"w": "majority"}
    proposal = {"policy": "broadcast", "consumers": 10}
    trial = api.command(EXTERNAL, db, {**cmd, "exchange": proposal}, rejection((2, 323)),
                        SourceReview(FIRST, rejection(2)))
    expected = [{"a": row["a"]} for row in ROWS]
    control = api.command(EXTERNAL, db, cmd, placement.cursor(Bag(expected), db + "." + COLL))
    read = {"find": COLL, "sort": {"_id": 1}}
    inspect = api.command(EXTERNAL, db, read, placement.cursor(ROWS, db + "." + COLL))
    plan = History(label, (seed, trial, control, inspect))
    return api.monitored(plan, CLIENT, CLIENT_FIRST) if driver else plan


def external_range(extended, *, driver):
    label = PREFIX + ("range_buffered" if extended else "range_default")
    db = ("c_" if driver else "w_") + label
    seed = api.command(EXTERNAL, db, {"insert": COLL, "documents": ROWS}, ok(n=len(ROWS)))
    query = range_request(extended)
    trial = api.command(EXTERNAL, db, query, rejection((2, 323)), SourceReview(FIRST, rejection(2)))
    ordinary = {k: v for k, v in query.items() if k != "exchange"}
    reply = placement.cursor([exchange.HIGH] * len(ROWS), db + "." + COLL)
    control = api.command(EXTERNAL, db, ordinary, replace(reply, absent=(*reply.absent, "cursors")))
    read = {"find": COLL, "sort": {"_id": 1}}
    inspect = api.command(EXTERNAL, db, read, placement.cursor(ROWS, db + "." + COLL))
    plan = History(label, (seed, trial, control, inspect))
    return api.monitored(plan, CLIENT, CLIENT_FIRST) if driver else plan


def histories(*, driver):
    for flag in (False, True):
        if not driver:
            yield producer(flag)
        yield external(flag, driver=driver)
        yield external_range(flag, driver=driver)


def independent(plan, index):
    first = 3 if plan.name.startswith("driver-") or plan.name.endswith(("_range", "_extended")) else 2
    return first <= index < len(plan.steps)
