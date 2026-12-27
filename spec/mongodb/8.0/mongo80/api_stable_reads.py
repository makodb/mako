"""Stable API v1 success controls for reads and catalog enumeration."""

from . import api_strict_fields as api, database_sizes, option_pairs, placement
from .terms import Bag, Contains, History, Number, ok, require


SUITE = "stable-read-options"
PREFIX = "api_stable_read_"
DATA = "api.stable_read"
CATALOG = "api.stable_listing"
OUT = "api.stable_out"
CLIENT = "client.stable_read"
COLL = "items"
OUTPUT = "copied"
ROWS = [{"_id": i, "tag": tag} for i, tag in enumerate(("k", "K", "b", "a"), 1)]
ORDER = {"_id": 1}
ENGLISH = {"locale": "en", "strength": 2}
COMMON = {**option_pairs.BASE, "collation": ENGLISH}
LET = {"minimum": 2}
SIZED = {"batchSize": 8}
NAMES = {"nameOnly": True}
OUTPUT_OPTIONS = {"writeConcern": {"w": 1}, "bypassDocumentValidation": False}
PARAMS = {
    "find": {**COMMON, "filter": {"_id": 2}, "sort": {"_id": -1}, "projection": {"tag": 0},
             "skip": 1, "limit": 2, **SIZED, "singleBatch": True,
             "allowDiskUse": True, "allowPartialResults": False, "let": LET},
    "count": {**COMMON, "query": {"_id": 2}, "limit": 2, "skip": 1, "$queryOptions": {}},
    "aggregate": {**COMMON, "pipeline": [{"$match": {"_id": 2}}], "allowDiskUse": True, "cursor": SIZED,
                  "let": LET, **OUTPUT_OPTIONS},
    "listCollections": {"filter": {"name": "absent"}, "cursor": {}, "cursor.batchSize": 8,
                        "nameOnly": True, "authorizedCollections": True},
    "listIndexes": {"cursor": {}, "cursor.batchSize": 8},
    "listDatabases": {"filter": {"name": "absent"}, "nameOnly": True, "authorizedDatabases": True}}


def inputs():
    return {(cmd, path) for cmd, fields in PARAMS.items() for path in fields}


def variant(cmd, path, enabled, db):
    require((cmd, path) in inputs(), "registered read field")
    body = {cmd: 1 if cmd.startswith("list") and cmd != "listIndexes" else COLL}
    if cmd == "find" and path != "sort":
        body["sort"] = ORDER
    if cmd == "aggregate":
        body["pipeline"] = []
        if path != "pipeline":
            if path == "collation":
                body["pipeline"].append({"$match": {"tag": "k"}})
            body["pipeline"].append({"$sort": ORDER})
        if path in OUTPUT_OPTIONS:
            body["pipeline"].append({"$out": OUTPUT})
        body["cursor"] = {}
    if path == "collation" and cmd in ("find", "count"):
        body["filter" if cmd == "find" else "query"] = {"tag": "k"}
    if path == "cursor.batchSize":
        body["cursor"] = {}
    if cmd == "listDatabases":
        body["filter"] = {"name": db}
    if path.startswith("authorized") or cmd == "listDatabases" and path == "filter":
        body.update(NAMES)
    if enabled:
        value = PARAMS[cmd][path]
        if path == "cursor.batchSize":
            body["cursor"]["batchSize"] = value
        elif path == "filter" and cmd == "listDatabases":
            # Both filters target only names reserved by this history.
            body[path] = {"name": db + "_absent"}
        else:
            body[path] = value
    return body


def expected(cmd, path, enabled, db, serial):
    ns = db + "." + COLL
    if cmd == "listDatabases":
        names = path != "nameOnly" or enabled
        exists = path != "filter" or not enabled
        return database_sizes.listing(db, "standalone", names=names, exists=exists, serial=serial).expect
    if cmd == "listCollections":
        row = {"name": COLL, "type": "collection"}
        if path != "authorizedCollections" and not (path == "nameOnly" and enabled):
            row = Contains({**row, "options": {}})
        rows = [] if path == "filter" and enabled else [row]
        return placement.cursor(rows, db + ".$cmd.listCollections")
    if cmd == "listIndexes":
        return placement.cursor([Contains({"name": "_id_", "key": ORDER})], ns)
    rows = ROWS
    if path == "collation":
        rows = ROWS[:2] if enabled else ROWS[:1]
    elif path == "sort":
        rows = ROWS[::-1] if enabled else Bag(ROWS)
    elif path == "pipeline":
        rows = ROWS[1:2] if enabled else Bag(ROWS)
    elif enabled:
        if path in ("filter", "query"):
            rows = ROWS[1:2]
        elif path == "projection":
            rows = [{"_id": row["_id"]} for row in ROWS]
        elif path == "skip":
            rows = ROWS[1:]
        elif path == "limit":
            rows = ROWS[:2]
    if cmd == "count":
        return ok(n=Number(len(rows), True))
    if cmd == "aggregate" and path in OUTPUT_OPTIONS:
        return placement.cursor([])
    return placement.cursor(rows, ns)


def read(db, coll):
    return api.command(DATA, db, {"find": coll, "sort": ORDER}, placement.cursor(ROWS, db + "." + coll))


def history(cmd, path, *, driver):
    label = PREFIX + cmd + "_" + path.replace("$", "").replace(".", "_")
    db = ("c_" if driver else "w_") + label.lower()
    steps = [api.command(DATA, db, {"insert": COLL, "documents": ROWS}, ok(n=len(ROWS)))]
    output = cmd == "aggregate" and path in OUTPUT_OPTIONS
    rule = OUT if output else CATALOG if cmd.startswith("list") else DATA
    for enabled in (False, True):
        body = variant(cmd, path, enabled, db)
        target = "admin" if cmd == "listDatabases" else db
        steps.append(api.command(rule, target, body, expected(cmd, path, enabled, db, int(enabled))))
        if output:
            steps.append(read(db, OUTPUT))
            if not enabled:
                # An unchanged first copy would otherwise pass the second readback.
                steps.append(api.command(OUT, db, {"delete": OUTPUT, "deletes": [{"q": {}, "limit": 0}]},
                                         ok(n=len(ROWS))))
                steps.append(api.command(OUT, db, {"find": OUTPUT}, placement.cursor([], db + "." + OUTPUT)))
    steps.append(read(db, COLL))
    plan = History(label, tuple(steps))
    return api.monitored(plan, CLIENT) if driver else plan


def combined(cmd, *, driver):
    require(cmd in ("find", "aggregate"), "read with variables")
    name = PREFIX + cmd + "_combined"
    db = ("c_" if driver else "w_") + name.lower()
    predicate = {"$expr": {"$gte": ["$_id", "$$minimum"]}}
    projection = {"tag": 0}
    opts = {**COMMON, "allowDiskUse": True, "let": LET}
    if cmd == "find":
        opts.update(filter=predicate, sort=ORDER, projection=projection, skip=1, limit=2, **SIZED, singleBatch=True)
    else:
        opts.update(pipeline=[{"$match": predicate}, {"$sort": ORDER}, {"$skip": 1}, {"$limit": 2},
                              {"$project": projection}], cursor=SIZED)
    expected_rows = [{"_id": row["_id"]} for row in ROWS if row["_id"] >= LET["minimum"]][1:3]
    seed = api.command(DATA, db, {"insert": COLL, "documents": ROWS}, ok(n=len(ROWS)))
    result = placement.cursor(expected_rows, db + "." + COLL)
    trial = api.command(DATA, db, {cmd: COLL, **opts}, result)
    plan = History(name, (seed, trial, read(db, COLL)))
    return api.monitored(plan, CLIENT) if driver else plan


def histories(*, driver):
    for name, fields in PARAMS.items():
        for path in fields:
            yield history(name, path, driver=driver)
    for name in ("find", "aggregate"):
        yield combined(name, driver=driver)


def independent(plan, index):
    return (3 if plan.name.startswith("driver-") else 2) <= index < len(plan.steps)
