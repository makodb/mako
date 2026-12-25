"""Catalog changes under strict version one with independent catalog observations."""

from . import api_read_fields as reads, api_strict_fields as api, api_write_fields as writes
from . import catalog_option_pairs, measurements, placement
from .terms import Bag, Contains, History, Long, Number, ok, require


SUITE = "strict-catalog-fields"
PREFIX = "api_catalog_field_"
TEST = "api.unstable_catalog"
CONTROL = "api.strict_catalog"
CLIENT = "client.strict_catalog"
FIELDS = {
    "create": {"autoIndexId": True, "size": Long(8192), "max": Long(10),
               "storageEngine": catalog_option_pairs.ENGINE,
               "indexOptionDefaults": {"storageEngine": catalog_option_pairs.ENGINE},
               "collation.version": "57.1", "changeStreamPreAndPostImages": {"enabled": False},
               "recordIdsReplicated": False, "flags": 0},
    "collMod": {"index.unique": True, "index.prepareUnique": True, "index.forceNonUnique": True,
                "changeStreamPreAndPostImages": {"enabled": False}, "timeseries.bucketRoundingSeconds": 60,
                "timeseries.bucketMaxSpanSeconds": 60, "timeseriesBucketsMayHaveMixedSchemaData": False,
                "dryRun": False, "collectionUUID": reads.UUID, "recordIdsReplicated": False},
    "createIndexes": {"ignoreUnknownIndexOptions": False, "returnOnStart": False, "collectionUUID": reads.UUID},
    "drop": {"collectionUUID": reads.UUID}, "dropIndexes": {"collectionUUID": reads.UUID}}
NAME = "items"
INDEX = {"name": "by_k", "key": {"k": 1}}
VALIDATOR = {"k": {"$gte": 0}}
BUILD = {"createIndexes": NAME, "indexes": [INDEX]}
BUILT = ok(numIndexesBefore=1, numIndexesAfter=2)


def issue(db, body, result):
    return api.command(CONTROL, db, body, result)


def catalog(db, opts=None, *, series=False):
    rows = []
    if opts is not None:
        rows.append(Contains({"name": NAME, "type": "timeseries" if series else "collection", "options": opts}))
    body = {"listCollections": 1, "filter": {"name": NAME}}
    return issue(db, body, placement.cursor(rows, db + ".$cmd.listCollections"))


def indexes(db, built, hidden=False):
    rows = [Contains({"name": "_id_", "key": {"_id": 1}})]
    if built:
        more = {"hidden": True} if hidden else {}
        absent = ("unique", "prepareUnique") + (() if hidden else ("hidden",))
        rows.append(Contains({**INDEX, **more}, absent))
    return issue(db, {"listIndexes": NAME}, placement.cursor(Bag(rows), db + "." + NAME))


def series_options(unit):
    fields = {"timeField": "at", "granularity": unit, "bucketMaxSpanSeconds": Number(measurements.SPANS[unit], True)}
    return Contains({"timeseries": Contains(fields, ("metaField",))})


def variants(db, name, path):
    if name == "create":
        body = {"create": NAME}
        options = {}
        if path == "collation.version":
            body["collation"] = {"locale": "en"}
            options = Contains({"collation": Contains({"locale": "en"})})
        return body, ok(), catalog(db), catalog(db, options)
    if name == "createIndexes":
        return BUILD, BUILT, indexes(db, False), indexes(db, True)
    if name == "drop":
        return {"drop": NAME}, ok(ns=db + "." + NAME, nIndexesWas=1), catalog(db, {}), catalog(db)
    if name == "dropIndexes":
        return {"dropIndexes": NAME, "index": INDEX["name"]}, ok(nIndexesWas=2), indexes(db, True), indexes(db, False)
    require(name == "collMod", "catalog operation")
    if path.startswith("index."):
        change = {"collMod": NAME, "index": {"name": INDEX["name"], "hidden": True}}
        return change, ok(hidden_old=False, hidden_new=True), indexes(db, True), indexes(db, True, hidden=True)
    if path.startswith("timeseries."):
        change = {"collMod": NAME, "timeseries": {"granularity": "minutes"}}
        return (change, ok(), catalog(db, series_options("seconds"), series=True),
                catalog(db, series_options("minutes"), series=True))
    body = {"collMod": NAME, "validator": VALIDATOR}
    return body, ok(), catalog(db, {}), catalog(db, Contains({"validator": VALIDATOR}))


def history(name, path, *, driver):
    label = PREFIX + name + "_" + path.replace(".", "_")
    db = ("c_" if driver else "w_") + label.removeprefix(PREFIX).lower()
    steps = []
    series = path.startswith("timeseries.")
    if name == "create":
        steps.append(catalog(db))
    elif series:
        initial = {"create": NAME, "timeseries": {"timeField": "at", "granularity": "seconds"}}
        steps.append(issue(db, initial, ok()))
    else:
        steps.append(issue(db, {"insert": NAME, "documents": reads.ROWS}, ok(n=1)))
        if name == "dropIndexes" or path.startswith("index."):
            steps.append(issue(db, BUILD, BUILT))
    body, result, before, after = variants(db, name, path)
    bad = writes.add(body, path, FIELDS[name][path])
    steps.extend([api.excluded(TEST, db, bad), before, issue(db, body, result), after])
    if name not in ("create", "drop") and not series:
        steps.append(issue(db, *reads.control(db, "find")))
    plan = History(label, tuple(steps))
    return api.monitored(plan, CLIENT) if driver else plan


def histories(*, driver):
    for name, fields in FIELDS.items():
        for path in fields:
            yield history(name, path, driver=driver)


def independent(plan, index):
    start = next(i for i, step in enumerate(plan.steps, 1) if
                 step.expect.fields.get("success") is False or TEST in step.rules)
    return start <= index < len(plan.steps)
