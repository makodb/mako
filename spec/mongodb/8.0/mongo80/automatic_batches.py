"""Ordered insert batches before automatic encryption, for a plain local schema.

The published single-write exception and the C bulk command budget
are separate predictions. The fixture never needs encrypted fields.
"""

from . import key_vault, stable_client
from .client import Call, ComparedCall
from .terms import Contains, require


SUITE = "automatic-batches"
COLLECTION = "mongoc_collection_insert_many"
BULK = "mongoc_bulkwrite_execute"
LIMIT = 2 * 1024 * 1024
# One insert model, one namespace and the three default command fields.
# Tests recalculate the lengths from the corresponding BSON documents.
C_SINGLE = LIMIT - 1000 - 43 - 26 - 55
C_PAIR = (LIMIT - 1000 - 43) // 2 - 55
SPLIT = "client.batch_automatic"
SINGLE = "client.batch_single_write"
BUDGET = "client.batch_bulk_budget"
REJECT = "client.batch_bulk_large_c"
ORDINARY = "client.batch_ordinary"
LOCAL = "client.batch_local_schema"
WARNING = "client.batch_schema_warning"


def batches(api, padding, count, *, automatic, c_budget=False):
    """Exact C budget for one namespace, or unambiguous published examples."""
    require(api in (COLLECTION, BULK) and type(padding) is int and 0 < padding <= 3_000_000
            and type(count) is int and 0 < count <= 4 and type(automatic) is bool
            and type(c_budget) is bool and (not c_budget or (api == BULK and automatic)),
            "fixed ordered inserts")
    if not automatic:
        return [list(range(count))]
    if c_budget:
        # C charges nsInfo only when adding the namespace to a new batch.
        if padding > C_SINGLE:
            return []
        capacity = (LIMIT - 1000 - 43) // (padding + 55)
    else:
        # Reserve room for variable headers and session fields. Avoid
        # predicting how two implementations handle marginal pairs.
        capacity = max(1, LIMIT // (padding + 28))
        if count > 1:
            require(min(capacity, count) * (padding + 55) + 4096 <= LIMIT,
                    "choose multi-write examples away from the envelope boundary")
    return [list(range(i, min(i + capacity, count))) for i in range(0, count, capacity)]


def event(api, ids):
    docs = [{"_id": i} for i in ids]
    if api == COLLECTION:
        return {"name": "insert", "database": "batches",
                "command": Contains({"insert": "docs", "ordered": True, "documents": docs})}
    return {"name": "bulkWrite", "database": "admin",
            "command": Contains({"bulkWrite": 1, "ordered": True, "errorsOnly": True,
                                 "nsInfo": [{"ns": "batches.docs"}],
                                 "ops": [{"insert": 0, "document": d} for d in docs]})}


def result(api, groups, automatic):
    ids = [i for group in groups for i in group]
    return Contains({"enabled": automatic, "success": bool(groups), "inserted": len(ids),
                     "tooLarge": not groups, "events": [event(api, ids) for ids in groups],
                     "analysis": groups if automatic else [], "stored": ids})


def program(api, case, padding, count, rule):
    auto = rule != ORDINARY
    command = "insert" if api == COLLECTION else "bulkWrite"
    request = {"api": api, "automaticBatch": True, "padding": padding, "count": count,
               "mode": "automatic" if auto else "ordinary"}
    groups = batches(api, padding, count, automatic=auto, c_budget=rule == BUDGET)
    step = Call((rule,), command, request, result(api, groups, auto))
    if rule == LOCAL:
        step = ComparedCall.alongside(step, WARNING, Contains({"schemaWarning": True}))
    if rule == SINGLE and api == BULK:
        alternate = batches(api, padding, count, automatic=True, c_budget=True)
        step = ComparedCall.alongside(step, REJECT, result(api, alternate, True))
    return key_vault.Program(f"automatic-{command}-{case}", (stable_client.annotate(step, None),), key_vault.PROFILE)


def histories():
    for api in (COLLECTION, BULK):
        yield program(api, "local", 8, 2, LOCAL)
        yield program(api, "fit", 1_010_000, 2, SPLIT)
        yield program(api, "split", 1_100_000, 2, SPLIT)
        yield program(api, "pack", 730_000, 3, SPLIT)
        yield program(api, "single", 2_100_000, 1, SINGLE)
        yield program(api, "ordinary", 1_100_000, 2, ORDINARY)
    yield program(BULK, "exact", C_SINGLE, 1, BUDGET)
    yield program(BULK, "overflow", C_SINGLE + 1, 1, BUDGET)
    yield program(BULK, "pair", C_PAIR, 2, BUDGET)
    yield program(BULK, "pair-overflow", C_PAIR + 1, 2, BUDGET)
