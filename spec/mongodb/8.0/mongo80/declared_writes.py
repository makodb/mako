"""State on either side of a type error for write fields outside the option tables."""

from dataclasses import replace

from . import bulk, legacy_fields as legacy
from .declared_catalog import rejected
from .option_pairs import monitored
from .terms import Contains, History, Number, ok


SUITE = "declaration-writes"
PREFIX = "typed_write_"
BULK = ("ops", "nsInfo", "cursor", "ops[].sort", "ops[].upsert")
LEGACY = {"findAndModify": {"batchSize": 1, "singleBatch": True},
          "delete": {"bypassDocumentValidation": False}}


def bulk_steps(db, path):
    model = bulk.Bulk(db, ("rows",))
    model.issue([{"insert": 0, "document": row} for row in (legacy.ONE, legacy.TWO)], sequences=False)
    model.read()
    operation = {"update": 0, "filter": {}, "sort": {"_id": -1}, "updateMods": {"$inc": {"x": 1}}}
    if path == "ops[].upsert":
        operation = {"update": 0, "filter": {"_id": 3}, "updateMods": {"$set": {"x": 9}}, "upsert": True}
    model.issue([operation], sequences=False)
    seed, empty_change, valid, changed = model.finish().steps
    if path == "cursor":
        # A batch of two exhausts the single result without a getMore.
        valid = replace(valid, request={**valid.request, "cursor": {"batchSize": 2}})
    bad = rejected(valid, path, "declaration.bulk_type")
    return seed, bad, empty_change, valid, changed


def legacy_steps(db, command, path):
    case = legacy.Case(db)
    case.seed()
    case.check([legacy.ONE, legacy.TWO])
    cmd = {**legacy.command(command), path: LEGACY[command][path]}
    if command == "delete":
        case.add("legacy.remove", cmd, ok(n=1))
        case.check([legacy.TWO])
    else:
        metadata = Contains({"n": Number(1, True), "updatedExisting": True})
        reply = Contains({"ok": Number(1), "value": legacy.ONE, "lastErrorObject": metadata},
                         ("cursor", "writeErrors", "writeConcernError"))
        case.add("legacy.modify", cmd, reply)
        case.check([{"_id": 1, "x": 2}, legacy.TWO])
    seed, before, valid, after = case.steps
    return seed, rejected(valid, path, "declaration.legacy_write_type"), before, valid, after


def histories(*, driver):
    for command, paths in {"bulkWrite": BULK, **LEGACY}.items():
        for path in paths:
            label = PREFIX + command + "_" + path.replace("[]", "").replace(".", "_")
            db = ("c_" if driver else "w_") + label
            steps = bulk_steps(db, path) if command == "bulkWrite" else legacy_steps(db, command, path)
            plan = History(label, steps)
            yield monitored(plan, "client.declared_writes") if driver else plan
