"""Signed limit and zero batch setters, with a separate historical option mapping."""

from . import stable_client
from .client import Call, ComparedCall, event
from .cursor_client import Window
from .histories import seed
from .terms import Bind, Contains, Kind, Long, Ref, ok, require, same_pattern

PREFIX = "driver-window_mapping_"
COMMAND = "client.setter_find"
MAPPING = "client.setter_mapping"
KEYS = ("limit", "batchSize", "singleBatch")
CASES = ((None, None), (0, None), (None, 0), (0, 0), (4, None), (4, 0),
         (-4, None), (-4, 1), (-4, 4), (-4, 9))


def mapped(limit, size):
    """Legacy signed CRUD input transformed to find options before sending."""
    require(type(limit) is int and type(size) is int and abs(limit) < 2**63 and abs(size) < 2**31,
            "representable magnitudes")
    single = limit < 0 or size < 0
    n = abs(limit)
    batch = n if single and n else abs(size)
    fields = {"limit": Long(n), "batchSize": Long(batch), "singleBatch": single}
    return {k: v for k, v in fields.items() if v}


def setters(limit, size):
    """libmongoc 2.6.1 unprimed setters write each option independently."""
    require((limit, size) in CASES and all(n is None or type(n) is int for n in (limit, size)),
            "selected signed limit and unsigned batch")
    fields = {}
    if limit is not None:
        fields["limit"] = Long(abs(limit))
        if limit < 0:
            fields["singleBatch"] = True
    if size is not None:
        fields["batchSize"] = Long(size)
    return fields


def start(c, options):
    find = {"find": c.collection, "filter": {}, "sort": c.order, **options}
    first = event(find, tuple(k for k in (*KEYS, "maxTimeMS") if k not in options))
    ns = "contract." + c.collection
    total = min(options.get("limit", 0) or len(c.rows), len(c.rows))
    take = min(total, options.get("batchSize", 101))
    held = take < total and not options.get("singleBatch", False)
    require(not held or take == 0, "one local batch or a single initial refresh")
    identifier = Bind("emptyPage", Kind.LIVE_CURSOR) if held else Long(0)
    header = Contains({"ns": ns, "id": identifier, "firstBatch": c.rows[:take]})
    events, replies = [first], [{"name": "find", "reply": ok(cursor=header)}]
    if held:
        more = {"getMore": Ref("emptyPage", Kind.LIVE_CURSOR), "collection": c.collection}
        events.append(event(more, (*KEYS, "maxTimeMS", "filter", "sort")))
        header = Contains({"ns": ns, "id": Long(0), "nextBatch": c.rows[:total]})
        replies.append({"name": "getMore", "reply": ok(cursor=header)})
        take = total
    require(take > 0, "nonempty first advance")
    fields = {"serverReplies": replies, "events": events, "advanced": True, "row": c.rows[0]}
    return Contains(fields, ("error",)), take


def history(limit, size):
    fields = setters(limit, size)

    def label(value):
        return "absent" if value is None else str(value).replace("-", "negative")

    c = Window("mapping_" + label(limit) + "_" + label(size))
    c.insert(seed(), many=True)
    c.open()
    if limit is not None:
        c.limit = limit
        c.record("cursor_set_limit", "client.window_limit", {"accepted": True}, args={"limit": Long(limit)})
        c.settings()
    if size is not None:
        c.size = size
        c.record("cursor_set_batch_size", "client.window_size", {}, args={"batchSize": size})
        c.settings()

    expected, take = start(c, fields)
    other, _ = start(c, mapped(c.limit, c.size))
    call = Call((COMMAND, "client.monitor"), "find", {"api": "mongoc_cursor_next", "observeServerReplies": True},
                expected)
    c.calls.append(ComparedCall.alongside(call, MAPPING, other))
    c.primed, c.end, c.position, c.current = True, take, 1, c.rows[0]
    c.inspect()
    while not c.done:
        c.advance()
    c.close()
    return c.finish()


def histories():
    return stable_client.ordinary(history(*case) for case in CASES)


def registered(plan):
    return any(p.name == plan.name and same_pattern(p, plan) for p in histories())
