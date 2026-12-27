"""Positive strict API write cases, preserving bulk operation variants."""

from copy import deepcopy
from dataclasses import replace

from . import api_strict_fields as api, api_write_fields as rejection, legacy_fields, placement
from . import write_option_pairs as writer
from .terms import History, ok, require


SUITE = "stable-write-options"
PREFIX = "api_stable_write_"
TEST = "api.stable_write"
BULK = "api.stable_bulk"
READ = "api.stable_images"
CLIENT = "client.stable_write"
COLL = "items"
SEQUENCES = rejection.SEQUENCES
BASE = ("bypassDocumentValidation", "ordered", "stmtId", "stmtIds")
CONSTANTS = {**legacy_fields.CONSTANTS, "jsScope": {}, "isMapReduce": False}
RUNTIME = ("runtimeConstants", *("runtimeConstants." + key for key in CONSTANTS))
SPECIAL = {"stmtId": 7, "stmtIds": [7], "singleBatch": True, "batchSize": 2}
OPERATIONS = {
    "insert": ("insert", "document"),
    "update": ("update", "filter", "multi", "updateMods", "upsert", "arrayFilters", "hint", "constants", "collation"),
    "delete": ("delete", "filter", "multi", "hint", "collation")}
FIELDS = {
    "insert": (*BASE, "documents"),
    "update": (*BASE, "updates", "let", *RUNTIME,
               *("updates[]." + key for key in ("q", "u", "c", "arrayFilters", "hint", "multi", "upsert", "collation"))),
    "delete": (*BASE, "deletes", "let", *("deletes[]." + key for key in ("q", "limit", "hint", "collation"))),
    "findAndModify": ("query", "fields", "sort", "batchSize", "singleBatch", "hint", "collation", "arrayFilters",
                      "remove", "update", "upsert", "new", "bypassDocumentValidation", "let", *RUNTIME, "writeConcern"),
    "bulkWrite": (*BASE, "ops", "nsInfo", "nsInfo[].ns", "cursor", "cursor.batchSize", "let", "errorsOnly")}
REQUIRED = {"insert": "documents", "update": "updates", "delete": "deletes",
            "findAndModify": "update", "bulkWrite": "ops"}


def inputs():
    for cmd, fields in FIELDS.items():
        for path in fields:
            yield cmd, path, None
    for op, fields in OPERATIONS.items():
        for key in fields:
            yield "bulkWrite", "ops[]." + key, op


def statement(db, cmd, path, op):
    require((cmd, path, op) in inputs(), "reviewed strict statement variant")
    source = path
    if path in SPECIAL or path in RUNTIME:
        source = REQUIRED[cmd]
    if cmd == "bulkWrite":
        if op == "delete":
            source = "ops[].delete"
        if path == "cursor":
            source = "cursor.batchSize"
        if path == "ops[].upsert":
            source = "ops[].update"
    payload = deepcopy(writer.command(cmd, source, COLL))
    target = payload.pop("$db")
    if path in SPECIAL:
        payload[path] = SPECIAL[path]
    if path in RUNTIME:
        runtime = dict(legacy_fields.CONSTANTS)
        if path in ("runtimeConstants.jsScope", "runtimeConstants.isMapReduce"):
            key = path.split(".")[-1]
            runtime[key] = CONSTANTS[key]
        payload["runtimeConstants"] = runtime
    if cmd == "bulkWrite":
        payload["nsInfo"] = [{"ns": db + "." + COLL}]
        if path == "cursor":
            payload["cursor"] = {}
        if path == "ops[].upsert":
            payload["ops"][0]["upsert"] = False
        if op == "delete" and path not in ("ops[].delete", "ops[].filter"):
            key = path.split(".")[-1]
            payload["ops"][0][key] = {"multi": False, **writer.SELECT}[key]
    rows = deepcopy(writer.ROWS)
    reply = writer.success(cmd, source, rows)
    return target if cmd == "bulkWrite" else db, payload, reply, rows


def history(cmd, path, op=None, *, driver, sequence=False):
    require(not sequence or cmd in SEQUENCES and not driver, "raw sequence mode")
    key = path.replace("[]", "").replace(".", "_")
    variant = op + "_" if op else ""
    label = PREFIX + ("seq_" if sequence else "") + cmd + "_" + variant + key
    db = ("sc_" if driver else "sw_") + label.removeprefix(PREFIX).lower()
    seed = api.command(READ, db, {"insert": COLL, "documents": writer.ROWS}, ok(n=len(writer.ROWS)))
    target, body, result, rows = statement(db, cmd, path, op)
    rule = BULK if cmd == "bulkWrite" else TEST
    trial = api.command(rule, target, body, result)
    if sequence:
        encoding = "bulk.sequences" if cmd == "bulkWrite" else "wire.sequence"
        trial = replace(trial, sequence=SEQUENCES[cmd], rules=(*trial.rules, encoding))

    def read(documents):
        return api.command(READ, db, {"find": COLL, "sort": {"_id": 1}}, placement.cursor(documents, db + "." + COLL))

    plan = History(label, (seed, read(writer.ROWS), trial, read(rows)))
    return api.monitored(plan, CLIENT) if driver else plan


def histories(*, driver):
    for cmd, path, op in inputs():
        yield history(cmd, path, op, driver=driver)
        if not driver and cmd in SEQUENCES:
            yield history(cmd, path, op, driver=False, sequence=True)


def independent(plan, index):
    return index == len(plan.steps) - 1
