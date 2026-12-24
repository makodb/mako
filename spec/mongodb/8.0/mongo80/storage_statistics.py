"""Selected WiredTiger fields, statistics request flags and bucket metadata."""

from dataclasses import replace

from . import internal_info, measurements, range_size, statistics
from .terms import Contains, History, Kind, Number, Step, ok


SUITE = "storage-statistics"
REJECT = Contains({"ok": Number(0), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY})


def details(label, options):
    m = statistics.populate("details_" + label)
    for fields in ({}, options, {}):
        statistics.collection(m)
        step = m.steps[-1]
        engine = {"cache": Kind.DOCUMENT}
        hidden = ("creationString", "metadata")
        if not fields.get("numericOnly"):
            engine.update(creationString=Kind.NONEMPTY, metadata=Kind.DOCUMENT)
            hidden = ()
        reply = replace(step.expect, fields={**step.expect.fields, "wiredTiger": Contains(engine, hidden)})
        if fields.get("validationLevel") == "strict":
            bad = {**step.request, **fields, "validationLevel": "invalid"}
            m.steps.insert(-1, Step(("wire.frame", "wire.body", "stats.invalid"), bad, REJECT))
        m.steps[-1] = replace(step, request={**step.request, **fields}, expect=reply,
                              rules=(*step.rules, "stats.detail"))
    return m.finish()


def malformed():
    m = statistics.populate("details_invalid")
    for option in ("validationLevel", "numericOnly", "waitForLock", "verbose"):
        request = {"collStats": m.collection, option: "invalid", "$db": m.database}
        m.steps.append(Step(("wire.frame", "wire.body", "stats.invalid"), request, REJECT))
    statistics.collection(m)
    return m.finish()


def lock_report():
    steps = []
    for value in (False, True, "invalid"):
        request = {"lockInfo": 1, "includeStorageEngineDump": value, "$db": "admin"}
        reply = internal_info.report() if type(value) is bool else REJECT
        steps.append(Step(("wire.frame", "wire.body", "locks.dump"), request, reply))
    return History("storage_dump", tuple(steps))


MIXED = "timeseriesBucketsMayHaveMixedSchemaData"


def mixed_query(bucket):
    key = MIXED
    path = "$md.options.storageEngine.wiredTiger.configString"
    # The release helper consults the prior field only when the engine
    # setting is absent. Verify a real time series on every observation.
    legacy = {"$ifNull": ["$md." + key, False]}
    current = {"$eq": [path, "app_metadata=(" + key + "=true)"]}
    value = {"$cond": [{"$eq": [{"$type": path}, "missing"]}, legacy, current]}
    project = {"_id": 0, "mixed": value, "time": "$md.options.timeseries.timeField"}
    return {"aggregate": bucket, "pipeline": [{"$listCatalog": {}}, {"$project": project}], "cursor": {}}


def mixed():
    s = measurements.Series("mixed_flag")
    s.create(measurements.META)
    s.insert(measurements.batch_input())
    bucket = "system.buckets." + s.name
    for enabled in (None, True, False):
        if enabled is not None:
            s.step("stats.mixed", {"collMod": s.name, MIXED: enabled}, ok())
        query = mixed_query(bucket)
        row = {"mixed": bool(enabled), "time": "time"}
        s.step("stats.mixed", query, measurements.batch("sensors." + bucket, [row]))
        s.catalog()
        s.find()
    return s.finish()


def histories():
    yield from range_size.limits()
    yield details("numeric", {"numericOnly": True})
    yield details("verbose", {"verbose": True, "waitForLock": False})
    for level in ("strict", "moderate", "off"):
        yield details(level, {"validationLevel": level, "waitForLock": True, "verbose": False, "numericOnly": False})
    yield malformed()
    yield lock_report()
    yield mixed()
