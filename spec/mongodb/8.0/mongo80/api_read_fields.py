"""Isolate one unstable read field under strict Stable API V1."""

from . import api_strict_fields as api, legacy_fields, placement
from .operator_trials import failure
from .terms import Binary, Contains, History, Long, Number, ok


SUITE = "strict-read-fields"
PREFIX = "api_read_field_"
EMPTY_INPUT = PREFIX + "aggregate__externalDataSources"
TEST = "api.unstable_read"
CONTROL = "api.strict_read"
CLIENT = "client.strict_read"
SCHEMA_ERROR = 6371205
UUID = Binary(bytes(range(16)), 4)
ENCRYPTION = {"type": 1, "schema": {}}
COMMON = {"encryptionInformation": ENCRYPTION, "sampleId": UUID}
LEGACY = {"$queryOptions": {}, "collectionUUID": UUID, "runtimeConstants": legacy_fields.CONSTANTS,
          "$_requestResumeToken": False, "$_resumeAfter": {}}
FIELDS = {
    "find": {**COMMON, **LEGACY, "min": {"_id": 1}, "max": {"_id": 2}, "returnKey": False,
             "showRecordId": False, "tailable": False, "oplogReplay": False,
             "noCursorTimeout": False, "awaitData": False, "term": Long(-1), "readOnce": False,
             "allowSpeculativeMajorityRead": False, "mirrored": False},
    "aggregate": {**COMMON, **LEGACY, "explain": True, "$_requestReshardingResumeToken": False,
                  "isMapReduceCommand": False, "$_passthroughToShard": {"shard": "one"},
                  "$_externalDataSources": []},
    "count": {**COMMON, "fields": {"_id": 1}, "mirrored": False},
    "listIndexes": {"includeBuildUUIDs": False, "includeIndexBuildInfo": False},
    "listCollections": {"includePendingDrops": False}}
ROWS = [{"_id": 1, "k": 7}]
COLL = "items"


def control(db, name):
    if name == "listCollections":
        body = {"listCollections": 1, "filter": {"name": COLL}, "nameOnly": True}
        result = placement.cursor([Contains({"name": COLL, "type": "collection"})], db + ".$cmd.listCollections")
    elif name == "listIndexes":
        body = {"listIndexes": COLL}
        result = placement.cursor([Contains({"name": "_id_", "key": {"_id": 1}})], db + "." + COLL)
    elif name == "count":
        body, result = {"count": COLL, "query": {}}, ok(n=Number(1, True))
    else:
        body = {"find": COLL} if name == "find" else {"aggregate": COLL, "pipeline": [], "cursor": {}}
        result = placement.cursor(ROWS, db + "." + COLL)
    return body, result


def history(name, path, *, driver):
    uid = PREFIX + name + "_" + path.replace("$", "")
    db = ("c_" if driver else "w_") + uid.lower()
    seed = api.command(CONTROL, db, {"insert": COLL, "documents": ROWS}, ok(n=1))
    body, result = control(db, name)
    review = second = None
    if name == "count":
        key = {"fields": "count_ignored", "mirrored": "count_metadata", "sampleId": "count_metadata",
               "encryptionInformation": "count_schema"}[path]
        review = ("api." + key, failure(SCHEMA_ERROR) if key == "count_schema" else result)
        second = "client." + key
    bad = api.excluded(TEST, db, {**body, path: FIELDS[name][path]}, ignored=review)
    good = api.command(CONTROL, db, body, result)
    read = api.command(CONTROL, db, *control(db, "find"))
    plan = History(uid, (seed, bad, good, read))
    return api.monitored(plan, CLIENT, second) if driver else plan


def histories(*, driver):
    for name, fields in FIELDS.items():
        for path in fields:
            yield history(name, path, driver=driver)


def empty_sources(*, driver):
    return history("aggregate", "$_externalDataSources", driver=driver)


def independent(plan, index):
    return index == (3 if plan.name.startswith("driver-") else 2)
