"""Atomic catalog changes. A failed typed request leaves the previous declaration visible."""

from dataclasses import replace

from . import catalog_declarations as catalog, catalog_option_pairs as options, measurements, storage_statistics
from .declared_catalog import COLL, rejected
from .operator_trials import WIRE
from .option_pairs import monitored
from .placement import cursor
from .terms import Bag, Contains, History, Number, Step, ok, require


SUITE = "declaration-changes"
PREFIX = "release_change_"
PRIMARY = catalog.index()
INDEX = catalog.SECOND
LOCATOR = {"name": INDEX["name"]}
PATTERN = {"keyPattern": INDEX["key"]}
IMAGES = "changeStreamPreAndPostImages"
MIXED = storage_statistics.MIXED
STAGE = [{"$match": {"score": 1}}]
VALIDATION = {"validator": {"score": {"$gte": 0}}, "validationAction": "error", "validationLevel": "strict"}
INDEX_FIELDS = ("index", "index.name", "index.keyPattern", "index.hidden", "index.expireAfterSeconds",
                "index.prepareUnique", "index.unique", "dryRun", "index.forceNonUnique")
OPTIONS = ("validator", "validationAction", "validationLevel", IMAGES, IMAGES + ".enabled", "cappedMax")
SERIES = ("timeseries", "timeseries.granularity", "timeseries.bucketRoundingSeconds",
          "timeseries.bucketMaxSpanSeconds", "expireAfterSeconds")
FIELDS = (*INDEX_FIELDS, *OPTIONS, *SERIES, "viewOn", "pipeline", MIXED)


def issue(db, body, reply, rule="declaration.change_state"):
    return Step((*WIRE, rule), {**body, "$db": db}, reply)


def transition(db, path, change, before, after, reply=None):
    control = issue(db, {"collMod": COLL, **change}, ok() if reply is None else reply)
    yield before
    invalid = rejected(control, path, "declaration.change_type")
    if path not in ("index.forceNonUnique", MIXED):
        invalid = replace(invalid, invalid_type=path)
    yield invalid
    yield before
    yield control
    yield after


def index_change(db, path):
    def listed(**fields):
        absent = tuple(k for k in ("unique", "hidden", "prepareUnique", "expireAfterSeconds") if k not in fields)
        items = Bag([PRIMARY, catalog.index(INDEX, absent=absent, **fields)])
        return issue(db, {"listIndexes": COLL}, cursor(items, db + "." + COLL))

    force = path == "index.forceNonUnique"
    target = {**INDEX, "unique": True} if force else INDEX
    yield issue(db, {"create": COLL}, ok())
    yield issue(db, {"createIndexes": COLL, "indexes": [target]}, ok(numIndexesBefore=1, numIndexesAfter=2))
    before = listed()
    reply = ok()
    if path in ("index", "index.name", "index.keyPattern", "index.hidden"):
        locator = PATTERN if path.endswith("keyPattern") else LOCATOR
        change = {"index": {**locator, "hidden": True}}
        reply, after = ok(hidden_old=False, hidden_new=True), listed(hidden=True)
    elif path == "index.expireAfterSeconds":
        change = {"index": {**LOCATOR, "expireAfterSeconds": 60}}
        reply = Contains({"ok": Number(1), "expireAfterSeconds_new": Number(60)}, ("expireAfterSeconds_old",))
        after = listed(expireAfterSeconds=Number(60, True))
    elif force:
        change = {"index": {**PATTERN, "forceNonUnique": True}}
        before = listed(unique=True)
        reply, after = ok(forceNonUnique_new=True), listed()
    else:
        prepare = {"index": {**LOCATOR, "prepareUnique": True}}
        if path == "index.prepareUnique":
            change, after = prepare, listed(prepareUnique=True)
        else:
            yield issue(db, {"collMod": COLL, **prepare}, ok())
            before = listed(prepareUnique=True)
            change = {"index": {**LOCATOR, "unique": True}}
            if path == "dryRun":
                change["dryRun"] = True
                after = before
            else:
                reply, after = ok(unique_new=True), listed(unique=True)
    yield from transition(db, path, change, before, after, reply)


def metadata(db, stored, *, absent=(), kind="collection"):
    row = Contains({"name": COLL, "type": kind, "options": Contains(stored, absent)})
    return options.inventory(db, COLL, [row])


def option_change(db, path):
    if path == "cappedMax":
        initial, change = options.CAP, {"cappedMax": 5}
        state = {"capped": True, "size": Number(initial["size"], True)}
        before = metadata(db, {**state, "max": Number(initial["max"], True)})
        after = metadata(db, {**state, "max": Number(5, True)})
    elif path.startswith(IMAGES):
        initial, change = {}, {IMAGES: {"enabled": True}}
        before, after = metadata(db, {}, absent=(IMAGES,)), metadata(db, change)
    else:
        initial = VALIDATION
        target = {"validator": {"score": {"$gte": 10}}, "validationAction": "warn", "validationLevel": "moderate"}
        change = {path: target[path]}
        before, after = metadata(db, initial), metadata(db, {**initial, **change})
    yield issue(db, {"create": COLL, **initial}, ok())
    yield from transition(db, path, change, before, after)


def series_change(db, path):
    def observed(series, lifetime=None):
        values = {k: Number(v, True) if k in measurements.CUSTOM else v for k, v in series.items()}
        state = {"timeseries": Contains(values)}
        if lifetime is not None:
            state["expireAfterSeconds"] = Number(lifetime, True)
        return metadata(db, state, absent=() if lifetime else ("expireAfterSeconds",), kind="timeseries")

    base = measurements.META
    if path in ("timeseries", "timeseries.granularity"):
        initial = {**base, "granularity": "seconds"}
        new = {"granularity": "minutes"}
    elif path == "expireAfterSeconds":
        initial, new = base, None
    else:
        initial, new = {**base, **measurements.CUSTOM}, dict.fromkeys(measurements.CUSTOM, 7200)
    yield issue(db, {"create": COLL, "timeseries": initial}, ok())
    if new:
        change, after = {"timeseries": new}, observed({**base, **new})
    else:
        change, after = {"expireAfterSeconds": 86400}, observed(base, 86400)
    yield from transition(db, path, change, observed(initial), after)


def view_change(db, path):
    rows = [{"_id": 1, "score": 1}, {"_id": 2, "score": 0}]
    for name, docs in (("first", rows), ("second", rows[1:])):
        yield issue(db, {"insert": name, "documents": docs}, ok(n=Number(len(docs), True)))

    def read(data):
        return issue(db, {"find": COLL, "sort": {"_id": 1}}, cursor(data, db + "." + COLL))

    initial = {"viewOn": "first", "pipeline": []}
    yield issue(db, {"create": COLL, **initial}, ok())
    if path == "pipeline":
        change, final = {**initial, "pipeline": STAGE}, rows[:1]
    else:
        change, final = {**initial, "viewOn": "second"}, rows[1:]
    yield from transition(db, path, change, read(rows), read(final))
    yield metadata(db, change, kind="view")


def mixed_change(db, path):
    yield issue(db, {"create": COLL, "timeseries": measurements.META}, ok())
    bucket = "system.buckets." + COLL
    query = storage_statistics.mixed_query(bucket)

    def read(flag):
        return issue(db, query, cursor([{"mixed": flag, "time": "time"}], db + "." + bucket), "stats.mixed")
    yield from transition(db, path, {MIXED: True}, read(False), read(True))


def history(path, *, driver):
    require(path in FIELDS, "reviewed collMod field")
    name = PREFIX + path.replace(".", "_")
    db = ("c_" if driver else "w_") + name
    build = (index_change if path in INDEX_FIELDS else option_change if path in OPTIONS else
             series_change if path in SERIES else mixed_change if path == MIXED else view_change)
    return History(name, tuple(build(db, path)), "replica" if path.startswith(IMAGES) else "standalone")


def histories(*, driver):
    for path in FIELDS:
        raw = history(path, driver=driver)
        yield monitored(raw, "client.declared_changes") if driver else raw
