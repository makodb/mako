"""Cursor lifetimes when a positive limit exactly fills a find or getMore batch."""

from dataclasses import replace

from .client import Client, ComparedCall, event
from .histories import seed
from .model import Model
from .terms import Bind, Contains, Kind, Long, Ref, require

ORDER = {"_id": 1}
EQUAL = (1, 2, 4)
MULTIPLE = ((4, 3), (4, 2), (3, 1))
UNCHANGED = "client.cursor_limit"
ADJUST = "client.cursor_adjusted"
BATCHES = "client.limit_batches"
LIVE = "client.limit_open"


def histories():
    for limit, size in [*((n, n) for n in EQUAL), *MULTIPLE]:
        for kill in (True, False):
            name = f"full_limit_{limit}_{size}_{int(kill)}"
            m = Model(name, name)
            m.issue({"insert": m.collection, "documents": seed()})
            base = {"find": m.collection, "filter": {}, "sort": {"_id": 1 if kill else -1}, "limit": limit}
            # These controls have a row remaining regardless of the disputed exact case.
            live = m.issue({**base, "limit": limit + 1, "batchSize": limit})
            if kill:
                m.issue({"killCursors": m.collection, "cursors": [live]})
            m.issue({"getMore": live, "collection": m.collection, "batchSize": 2})
            cursor = m.issue({**base, "batchSize": size})
            remaining = limit - size
            while remaining:
                take = min(remaining, size)
                cursor = m.issue({"getMore": cursor, "collection": m.collection, "batchSize": take})
                remaining -= take
            require(cursor is None and m.steps[-1].review, "two exact-limit predictions")
            # Compare a larger batch, an explicit close and an underfilled limit independently.
            m.issue({**base, "batchSize": limit + 1})
            m.issue({**base, "batchSize": size, "singleBatch": True})
            m.issue({**base, "filter": {"_id": 0}, "batchSize": limit})
            if limit == 1:
                m.issue({**base, "singleBatch": True})
            yield m.finish()


def calls(limit, size, *, short=False, first=False):
    """Use a real collection helper and drain the returned cursor through cursor_next."""
    require((limit, size) in MULTIPLE or limit in EQUAL and size in (limit, limit + 1), "bounded cursor case")
    require(not first or limit == size == 1 and not short, "one-row command")
    suffix = "first" if first else "short" if short else "full"
    c = Client(f"full_limit_{limit}_{size}_{suffix}")
    c.insert(seed(), many=True)
    selector = {"_id": 0} if short else {}
    options = {"sort": ORDER, "limit": limit, **({"singleBatch": True} if first else {"batchSize": size})}
    command = {"find": c.collection, "filter": selector, **options}
    rows = [] if short else sorted(c.data.values(), key=lambda r: r["_id"])[:limit]
    commands = [command]
    counts = [min(len(rows), size)]
    remaining = len(rows) - counts[0]
    while remaining:
        take = min(remaining, size)
        ref = Ref("page" + str(len(commands)), Kind.LIVE_CURSOR)
        commands.append({"getMore": ref, "collection": c.collection, "batchSize": Long(take)})
        counts.append(take)
        remaining -= take
    absent = ("batchSize", "tailable", "awaitData", "noCursorTimeout") if first else ("singleBatch",)
    rule = "client.first_shape" if first else UNCHANGED
    def batch(identity, count):
        return Contains({"id": identity, "count": count, "ns": "contract." + c.collection})

    batches = [batch(Bind("page" + str(i), Kind.LIVE_CURSOR) if i < len(counts) else Long(0), n)
               for i, n in enumerate(counts, 1)]
    c.call("find_with_opts", {"filter": selector, "opts": options, "observeCursor": True},
           (rule, BATCHES), commands, absent=absent, rows=rows, batches=batches)
    call = c.calls[-1]
    # The matcher binds completed batches before comparing their outgoing requests.
    fields = {"batches": batches, **call.expect.fields}
    call = c.calls[-1] = replace(call, expect=replace(call.expect, fields=fields))
    if not first and limit == size:
        adjusted = event({**command, "batchSize": limit + 1}, absent)
        other = replace(call.expect, fields={**call.expect.fields, "events": [adjusted]})
        c.calls[-1] = ComparedCall.alongside(call, ADJUST, other)
    elif (limit, size) in MULTIPLE:
        # A review is independent of the primary binding environment.
        more = {"getMore": Kind.LIVE_CURSOR, "collection": c.collection}
        events = [event(command, absent), *[event({**more, "batchSize": item["batchSize"]})
                                           for item in commands[1:]], event({**more, "batchSize": Long(1)})]
        held = [batch(Kind.LIVE_CURSOR, n) for n in counts] + [batch(Long(0), 0)]
        other = replace(call.expect, fields={**fields, "batches": held, "events": events})
        c.calls[-1] = ComparedCall.alongside(call, LIVE, other)
    return c.finish()


def clients():
    for n in EQUAL:
        yield calls(n, n)
        yield calls(n, n, short=True)
        yield calls(n, n + 1)
    for n, size in MULTIPLE:
        yield calls(n, size)
    yield calls(1, 1, first=True)
