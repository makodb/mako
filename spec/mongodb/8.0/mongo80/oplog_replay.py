"""Bounded, nontransactional applyOps entries on disposable replica data."""

from dataclasses import replace

from .model import Model
from .routing import admin
from .sessions import ANONYMOUS, UNUSED
from .terms import Contains, Kind, Long, Millis, Number, SourceReview, Timestamp, fail, ok, require


SUITE = "oplog-replay"
APPLY = "applyOps"
FIRST = {"_id": 1, "value": 10}


def start(label, unique=False):
    m = Model("replay_" + label, "items", "catalog_replay_" + label, profile="replica")
    m.issue({"insert": m.collection, "documents": [FIRST]})
    if unique:
        m.issue({"createIndexes": m.collection, "indexes": [
            {"key": {"value": 1}, "name": "only_value", "unique": True}]})
    return m


def entry(m, kind, document, **extra):
    return {"op": kind, "ns": m.database + "." + m.collection, "o": document, **extra}


def update(m, ident, value):
    return entry(m, "u", {"$v": 2, "diff": {"u": {"value": value}}}, o2={"_id": ident})


def replay(m, rule, ops, result, records, **options):
    step = admin("replay." + rule, {APPLY: ops, **options}, result)
    m.steps.append(step)
    m.state.data = {row["_id"]: row for row in records}
    m.issue({"find": m.collection, "filter": {}, "sort": {"_id": 1}})
    return m.finish()


def applied(count):
    return ok(applied=count, results=[True] * count)


def ordered():
    m = start("ordered")
    inserted = entry(m, "i", {"_id": 2, "obsolete": True})
    changed = entry(m, "u", {"$v": 2, "diff": {"d": {"obsolete": False}, "i": {"value": 81}}},
                    o2={"_id": 2})
    deleted = entry(m, "d", {"_id": 1})
    return replay(m, "ordered", [inserted, changed, deleted], applied(3), [{"_id": 2, "value": 81}])


def upsert(value):
    require(value is None or type(value) is bool, "upsert switch")
    m = start("default" if value is None else "enabled" if value else "disabled")
    fields = {} if value is None else {"alwaysUpsert": value}
    rows = [{"_id": 1, "value": 31}]
    outcome = applied(2)
    if value is False:
        outcome = Contains({"ok": Number(0), "errmsg": Kind.NONEMPTY, "applied": 2, "results": [True, False]})
    else:
        rows.append({"_id": 2, "value": 32})
    return replay(m, "upsert", [update(m, 1, 31), update(m, 2, 32)], outcome, rows, **fields)


def conflict(prefix):
    m = start("second_conflict" if prefix else "first_conflict", unique=True)
    rows = [FIRST]
    before = {"_id": 2, "value": 20}
    if prefix:
        rows.append(before)
    acts = [entry(m, "i", row) for row in ([before] if prefix else []) +
            [{"_id": 3, "value": 10}, {"_id": 4, "value": 40}]]
    results = ([True] if prefix else []) + [False]
    result = Contains({**fail(11000).fields, "applied": len(results), "results": results})
    return replay(m, "conflict", acts, result, rows)


def rejected(field):
    m = start("bad_" + field)
    change = update(m, 1, 99)
    if field == "version":
        change["o"]["$v"] = 3
        return replay(m, "invalid", [change], fail(4772600), [FIRST])
    if field in ("empty", "condition"):
        condition = {"ns": change["ns"], "q": {"_id": 1}, "res": {"value": 10}}
        return replay(m, "invalid", [change], fail(6711600), [FIRST],
                      preCondition=[] if field == "empty" else [condition])
    require(field in ("prepare", "partialTxn", "count"), "transaction envelope field")
    # No attempt to create a transaction via the administrative command.
    reject = Contains({"ok": Number(0), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY})
    return replay(m, "types", [change], reject, [FIRST], **{field: "malformed"})


def reserved(flag):
    m = start("typed_" + flag)
    value = {"prepare": False, "partialTxn": False, "count": Long(1)}[flag]
    rejection = Contains({"ok": Number(0), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY})
    m.issue({"find": m.collection, "filter": {}, "sort": {"_id": 1}})
    operations = [update(m, 1, 55)]
    plan = replay(m, "omitted", operations, applied(1), [{"_id": 1, "value": 55}])
    seed, before, ordinary, after = plan.steps
    bad = admin("replay.types", {APPLY: operations, flag: "malformed"}, rejection)
    step = admin("replay.reserved", {APPLY: operations, flag: value}, rejection)
    strict = replace(step, review=SourceReview("replay.typed", applied(1)))
    return replace(plan, steps=(seed, bad, before, strict, before, ordinary, after))


TXN_ERRORS = {"partialTxn": 31056, "count": 31240, "prepare": 51145,
              "commitTransaction": 50987, "abortTransaction": 50972}


def nested(flag):
    # The transaction markers belong to an oplog command entry, not the
    # administrative envelope. Use a fixed session with no live transaction.
    m = start("nested_" + flag)
    if flag in ("commitTransaction", "abortTransaction"):
        cmd = {flag: 1}
    else:
        cmd = {APPLY: [update(m, 1, 99)], flag: Long(2) if flag == "count" else True}
    op = {"op": "c", "ns": "admin.$cmd", "o": cmd, "lsid": {"id": UNUSED, "uid": ANONYMOUS},
          "ts": Timestamp((1699999999 << 32) + 7), "t": Long(1), "wall": Millis(1699999999000),
          "txnNumber": Long(3)}
    return replay(m, "transaction", [op], fail(TXN_ERRORS[flag]), [FIRST])


def histories():
    return [replay(start("empty"), "empty", [], ok(), [FIRST]), ordered(),
            *(upsert(option) for option in (True, False, None)),
            *(conflict(prefix) for prefix in (False, True)),
            *(reserved(flag) for flag in ("prepare", "partialTxn", "count")),
            *(nested(flag) for flag in TXN_ERRORS),
            *(rejected(field) for field in ("empty", "condition", "version", "prepare", "partialTxn", "count"))]
