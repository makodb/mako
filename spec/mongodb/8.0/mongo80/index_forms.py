"""Stored index definitions, release-only options and derived time-series keys."""

from . import measurements
from .placement import cursor
from .routing import WIRE, admin
from .terms import Bag, Contains, History, Millis, Number, OneOf, OrderedDocument, Step, fail, ok, require


SUITE = "index-forms"
PROFILE = "columnstore-enabled"
FLAG = "featureFlagColumnstoreIndexes"
COLL = "records"
ID = {"name": "_id_", "key": {"_id": 1}, "v": 2}
COLUMN = {"key": {"$**": "columnstore"}, "name": "projected", "columnstoreProjection": {"a": 1, "b": 1},
          "columnstoreCompressor": "zlib"}
INDEX_FIELDS = ("bucketSize", "dropDups", "originalSpec", "columnstoreProjection", "columnstoreCompressor")


def definition(fields):
    return Contains(fields, tuple(k for k in (*INDEX_FIELDS, "spec", "buildUUID", "indexBuildInfo") if k not in fields))


def listings(db, coll, specs, rule):
    for detail in (False, True):
        options = {"includeIndexBuildInfo": True} if detail else {}
        entries = [definition(spec) for spec in specs]
        if detail:
            entries = [Contains({"spec": v}, ("buildUUID", "indexBuildInfo")) for v in entries]
        request = {"listIndexes": coll, **options, "$db": db}
        yield Step((*WIRE, rule), request, cursor(Bag(entries), db + "." + coll))


def time_series(direction):
    require(type(direction) is int and direction in (1, -1), "measurement key direction")
    s = measurements.Series("stored_" + ("asc" if direction == 1 else "desc"))
    s.create({"timeField": "time"})
    s.insert([{"_id": 1, "time": Millis(0), "x": 1}])
    s.indexes()
    buckets = "system.buckets." + s.name
    rule = "stored.measurement"
    spec = {"name": "by_metric", "key": {"x": direction}}
    s.step(rule, {"createIndexes": s.name, "indexes": [spec]}, ok())
    original = {**spec, "v": 2}
    prefix = ("min", "max") if direction == 1 else ("max", "min")
    key = OrderedDocument({"control." + bound + ".x": direction for bound in prefix})
    stored = {**original, "key": key, "originalSpec": definition(original)}
    s.steps.extend(listings("sensors", buckets, [stored], rule))
    s.step(rule, {"listIndexes": s.name}, cursor([definition(original)], "sensors." + s.name))
    selector = spec["key"] if direction == 1 else spec["name"]
    s.step(rule, {"dropIndexes": s.name, "index": selector}, ok())
    s.steps.extend(listings("sensors", buckets, [], rule))
    s.indexes()
    s.find()
    return s.finish()


def legacy():
    db = "stored_legacy"
    rule = "stored.legacy"
    steps = []

    def add(cmd, reply):
        steps.append(Step((*WIRE, rule), {**cmd, "$db": db}, reply))

    docs = [{"_id": i, "a": "duplicate"} for i in (1, 2)]
    add({"insert": COLL, "documents": docs}, ok(n=2))
    spec = {"name": "unique_a", "key": {"a": 1}, "unique": True}
    command = {"createIndexes": COLL, "indexes": [{**spec, "dropDups": True}]}
    add(command, fail(11000))
    add({"find": COLL, "sort": {"_id": 1}}, cursor(docs, db + "." + COLL))
    steps.extend(listings(db, COLL, [ID], rule))
    add({"delete": COLL, "deletes": [{"q": {"_id": 2}, "limit": 1}]}, ok(n=1))
    add(command, ok(numIndexesBefore=1, numIndexesAfter=2))
    steps.extend(listings(db, COLL, [ID, {**spec, "v": 2}], rule))
    error = Contains({"index": 0, "code": 11000})
    add({"insert": COLL, "documents": docs[1:]}, Contains({"ok": Number(1), "n": 0, "writeErrors": [error]}))
    add({"find": COLL}, cursor(docs[:1], db + "." + COLL))
    return History(db, tuple(steps))


def columns(enabled):
    db = "stored_columns_" + ("enabled" if enabled else "disabled")
    rule = "stored.columns" if enabled else "stored.retired"
    steps = [admin("stored.feature", {"getParameter": 1, FLAG: 1}, ok(**{FLAG: Contains({"value": enabled})}))]
    steps.append(Step((*WIRE, rule), {"create": COLL, "$db": db}, ok()))

    def build(index, reply):
        steps.append(Step((*WIRE, rule), {"createIndexes": COLL, "indexes": [index], "$db": db}, reply))

    if enabled:
        build({**COLUMN, "columnstoreCompressor": "unknown"}, fail(197))
        build({**COLUMN, "unique": True}, fail(67))
        steps.extend(listings(db, COLL, [ID], rule))
        build(COLUMN, ok(numIndexesBefore=1, numIndexesAfter=2))
        steps.extend(listings(db, COLL, [ID, {**COLUMN, "v": 2}], rule))
        drop = {"dropIndexes": COLL, "index": COLUMN["name"], "$db": db}
        steps.append(Step((*WIRE, rule), drop, ok()))
    else:
        build({"key": {"a": "columnstore"}, "name": "unsupported"}, OneOf((fail(238), fail(67))))
        build({"key": {"a": "geoHaystack"}, "name": "retired"}, fail(67))
    steps.extend(listings(db, COLL, [ID], rule))
    return History(db, tuple(steps), PROFILE if enabled else "standalone")


def histories():
    yield legacy()
    for direction in (1, -1):
        yield time_series(direction)
    yield columns(False)
    yield columns(True)
