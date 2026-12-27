"""Capture ordered BSON, page boundaries and errors for aggregation replay."""
from copy import deepcopy

from bson import BSON, Int64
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
        api = {key: command[key] for key in ("apiVersion", "apiStrict", "apiDeprecationErrors") if key in command}
        while cursor["id"]:
            cursor = db.command({"getMore": cursor["id"], "collection": cursor["ns"].split(".", 1)[1],
                                 "batchSize": 2, **api})["cursor"]
            rows.extend(cursor["nextBatch"])
            batches.append(len(cursor["nextBatch"]))
        return {"ok": 1.0, "batches": batches, "rows": rows}
    except OperationFailure as error:
        return {key: error.details[key] for key in ("ok", "code", "codeName", "errmsg") if key in error.details} | {
            "batches": batches, "rows": rows}


def normalize_collection_uuids(records):
    """Check the UUID type and mask only the server-generated payload."""
    from bson import Binary

    for row in records:
        if "listCollections" in row["command"] and not row["command"].get("nameOnly"):
            row["normalizeCollectionUUID"] = True
            for entry in row["expected"]["rows"]:
                if entry["type"] in ("view", "timeseries"):
                    assert "uuid" not in entry["info"]
                    continue
                uuid = entry["info"]["uuid"]
                assert isinstance(uuid, Binary) and uuid.subtype == 4 and len(uuid) == 16
                entry["info"]["uuid"] = Binary(bytes(16), 4)
    return records


def capture_pipeline(address, client, database, setup, cases, *, execute=run):
    records = []
    with client(address) as connection:
        db = connection[database]
        for command in setup:
            db.command(command)
        for name, command, between in cases:
            expected = execute(db, command, between)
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


def capture_cursor_steps(address, client, database, cases):
    """Read a finite script of continuations, including intentionally live cursors.

    Each step runs its writes before the next getMore. Preserve batch boundaries
    and validate continuation IDs before replacing the generated cursor ID.
    """
    def execute(db, command):
        try:
            return db.command(command)
        except OperationFailure as error:
            return error.details

    records = []
    with client(address) as connection:
        db = connection[database]
        for name, setup, command, steps in cases:
            for item in setup:
                reply = db.command(item)
                assert not reply.get("writeErrors"), (item, reply)
            reply = execute(db, command)
            original = reply.get("cursor", {}).get("id", 0)
            collection = "$cmd.bulkWrite" if "bulkWrite" in command else command["find"]
            replies = []
            try:
                for index in range(len(steps) + 1):
                    replies.append(reply)
                    cursor = reply.get("cursor")
                    if not cursor or not cursor["id"]:
                        break
                    assert cursor["id"] == original
                    cursor["id"] = Int64(1)
                    if index == len(steps):
                        break
                    changes, options = steps[index]
                    for item in changes:
                        result = db.command(item)
                        assert not result.get("writeErrors"), (item, result)
                    reply = execute(db, {"getMore": original, "collection": collection, **options})
            finally:
                if original:
                    db.command({"killCursors": collection, "cursors": [original]})
            record = {"case": name, "setup": [{**x, "$db": database} for x in setup],
                      "command": {**command, "$db": database},
                      "steps": [{"changes": [{**x, "$db": database} for x in changes],
                                 "options": options} for changes, options in steps],
                      "expected": {"replies": replies}}
            records.append(deepcopy(record))
    return records


def capture_commands(address, client, database, cases, normalize=None, *, send=None,
                     independent_setups=False):
    """Record complete non-cursor replies and the changes that precede each request."""
    records = []
    with client(address) as connection:
        def execute(request):
            db = connection[request["$db"]]
            body = {k: v for k, v in request.items() if k != "$db"}
            return send(db, body) if send else db.command(body)

        for name, changes, command in cases:
            setup = []
            for change in changes:
                action = {**change, "$db": change.get("$db", database)}
                reply = execute(action)
                assert not reply.get("writeErrors"), (action, reply)
                setup.append(action)
            request = {**command, "$db": command.get("$db", database)}
            try:
                reply = execute(request)
            except OperationFailure as error:
                reply = error.details
            assert "cursor" not in reply, name
            if normalize is not None:
                normalize(connection[request["$db"]], request, reply)
            # Opt in only when every setup creates a self-contained group.
            # Its marker is the first BSON field for cheap replay scheduling.
            start = {"freshStore": True} if independent_setups and setup else {}
            if independent_setups and not records and not start:
                raise ValueError("an independent trace must begin with setup")
            records.append(deepcopy({**start, "case": name, "setup": setup, "command": request,
                                     "reply": True, "expected": reply}))
    return records


def capture_wire(address, cases, *, raw=False):
    """Retain an OP_MSG frame byte-for-byte. Check the reply and a following ping."""
    from bson.raw_bson import RawBSONDocument
    from transaction_generic_wire_cases import exchange

    records = []
    for name, encoded in cases:
        result = exchange(address, encoded)
        assert not result["closed"], name
        responses = result["replies"]
        ping = responses.pop()
        assert ping["response_to"] == 10 and BSON(bytes.fromhex(ping["reply"])).decode() == {"ok": 1.0}
        expected = {}
        if responses:
            reply, = responses
            data = bytes.fromhex(reply["reply"])
            expected = {"responseTo": reply["response_to"], "flags": reply["flags"],
                        "body": RawBSONDocument(data) if raw else BSON(data).decode()}
        records.append({"case": name, "setup": [], "frame": encoded, "expected": expected})
    return records


def compare_pipeline(addresses, client, capture):
    actual, reference = [capture(address, client) for address in addresses]
    for left, right in zip(actual, reference, strict=True):
        assert BSON.encode(left) == BSON.encode(right), (left, right)
    return len(reference)
