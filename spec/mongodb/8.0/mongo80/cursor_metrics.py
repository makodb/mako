"""Per-response cursor execution metrics in the 8.0 direct server profile."""

from .placement import cursor
from .terms import Bag, Bind, Contains, History, Kind, Long, RecordAt, RecordBatch, Ref, Step, ok

SUITE = "cursor-metrics"
FEATURE = "includeQueryStatsMetrics"
COLL = "items"
ROWS = [{"_id": i, "a": 1, "b": 4 - i} for i in range(5)]


def metrics(scanned, *, keys=0, sort=False):
    return Contains({"keysExamined": Long(keys), "docsExamined": Long(scanned),
                     "workingTimeMillis": Kind.COUNTER, "bytesRead": Kind.COUNTER,
                     "readingTimeMicros": Kind.COUNTER, "numInterruptChecks": Kind.COUNTER,
                     "hasSortStage": sort, "usedDisk": False, "fromMultiPlanner": False,
                     "fromPlanCache": Kind.BOOLEAN if scanned else False})


def reply(ns, batch, data=None, *, handle=Long(0), more=False):
    fields = {"ns": ns, "id": handle, "nextBatch" if more else "firstBatch": batch}
    if data is not None:
        return ok(cursor=Contains({**fields, "metrics": data}))
    return ok(cursor=Contains(fields, ("metrics",)))


def wire(db, rule, cmd, response):
    return Step(("wire.frame", "wire.body", rule), {**cmd, "$db": db}, response)


def seed(db, rows=ROWS):
    return wire(db, "insert.batch", {"insert": COLL, "documents": rows}, ok(n=len(rows)))


def scan(op, kind, enabled):
    label = "default" if enabled is None else "on" if enabled else "off"
    db = "metrics_" + op + "_" + kind + "_" + label
    collection = "view" if kind == "view" else COLL
    steps = [] if kind == "missing" else [seed(db)]
    if kind == "view":
        view = {"create": collection, "viewOn": COLL, "pipeline": [{"$match": {"a": 1}}]}
        steps.append(wire(db, "metrics.scan", view, ok()))
    cmd = {op: collection}
    if enabled is not None:
        cmd[FEATURE] = enabled
    if op == "aggregate":
        cmd.update(pipeline=[{"$sort": {"b": 1}}], cursor={})
        rows = list(reversed(ROWS))
    else:
        cmd.update(filter={"a": 1})
        rows = Bag(ROWS)
    if kind == "index":
        cmd.update(filter={"_id": 2}, hint={"_id": 1})
        rows = [ROWS[2]]
    if kind == "missing":
        rows = []
    count = {"index": 1, "missing": 0}.get(kind, 5)
    stats = metrics(count, keys=int(kind == "index"), sort=op == "aggregate") if enabled else None
    steps.append(wire(db, "metrics.scan", cmd, reply(db + "." + collection, rows, stats)))
    return History(db, tuple(steps))


def more(enabled, *, first=False):
    label = "default" if enabled is None else "on" if enabled else "off"
    db = "metrics_continue_" + label + ("_initial" if first else "")
    ns = db + "." + COLL
    docs = [{"_id": i} for i in (4, 1, 3, 2, 0)]
    steps = [seed(db, docs)]
    order = {"find": COLL, "showRecordId": True, "sort": {"_id": 1}}
    steps.append(wire(db, "find.identity", order, cursor(Bind("order", RecordBatch(5)), ns)))
    natural = [{"_id": RecordAt(Ref("order"), i, "_id")} for i in range(5)]
    cmd = {"find": COLL, "batchSize": 1, "hint": {"$natural": 1}}
    if first:
        cmd[FEATURE] = True
    opening = reply(ns, natural[:1], metrics(1) if first else None, handle=Bind("live", Kind.LIVE_CURSOR))
    steps.append(wire(db, "metrics.scan", cmd, opening))
    get = {"getMore": Ref("live", Kind.LIVE_CURSOR), "collection": COLL, "batchSize": 100}
    if enabled is not None:
        get[FEATURE] = enabled
    steps.append(wire(db, "metrics.more", get, reply(ns, natural[1:], metrics(4) if enabled else None, more=True)))
    return History(db, tuple(steps))


def histories():
    from .declared_booleans import before_last
    rule = "declaration.stats_flag"
    for op in ("find", "aggregate"):
        for enabled in (None, False, True):
            plan = scan(op, "plain", enabled)
            yield before_last(plan, rule, FEATURE) if enabled else plan
    for kind in ("missing", "index", "view"):
        yield scan("find", kind, True)
    for enabled in (None, False, True):
        plan = more(enabled)
        yield before_last(plan, rule, FEATURE) if enabled else plan
    yield more(True, first=True)
