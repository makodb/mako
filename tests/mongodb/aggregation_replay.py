"""Capture ordered BSON, page boundaries and errors for aggregation replay."""
from copy import deepcopy

from bson import BSON
from pymongo.errors import OperationFailure


def aggregate(pipeline, batch=101, source="left", **options):
    return {"aggregate": source, "pipeline": pipeline, "cursor": {"batchSize": batch}, **options}


def run(db, command, between):
    batches = []
    rows = []
    try:
        cursor = db.command(command)["cursor"]
        rows.extend(cursor["firstBatch"])
        batches.append(len(rows))
        for change in between:
            db.command(change)
        api = {key: command[key] for key in ("apiVersion", "apiStrict") if key in command}
        while cursor["id"]:
            cursor = db.command({"getMore": cursor["id"], "collection": cursor["ns"].split(".", 1)[1],
                                 "batchSize": 2, **api})["cursor"]
            rows.extend(cursor["nextBatch"])
            batches.append(len(cursor["nextBatch"]))
        return {"ok": 1.0, "batches": batches, "rows": rows}
    except OperationFailure as error:
        return {key: error.details[key] for key in ("ok", "code", "codeName", "errmsg") if key in error.details} | {
            "batches": batches, "rows": rows}


def capture_pipeline(address, client, database, setup, cases):
    records = []
    with client(address) as connection:
        db = connection[database]
        for command in setup:
            db.command(command)
        for name, command, between in cases:
            expected = run(db, command, between)
            # A generator may reuse and modify nested stages for its next case.
            # Keep the exact request that produced this reply.
            request = {
                "case": name,
                "setup": [{**item, "$db": database} for item in setup] if not records else [],
                "command": {**command, "$db": database},
                "between": [{**item, "$db": database} for item in between],
            }
            records.append({**deepcopy(request), "expected": expected})
    return records


def compare_pipeline(addresses, client, capture):
    actual, reference = [capture(address, client) for address in addresses]
    for left, right in zip(actual, reference, strict=True):
        assert BSON.encode(left) == BSON.encode(right), (left, right)
    return len(reference)
