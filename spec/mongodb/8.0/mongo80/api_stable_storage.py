"""Stable v1 time series, clustered storage and capped collection changes."""

from . import api_strict_fields as api, catalog_declarations as catalog, measurements, option_pairs, placement
from .operator_trials import WIRE
from .terms import Contains, History, IfPresent, Long, Millis, Number, Step, ok


SUITE = "stable-storage-options"
PREFIX = "api_stable_storage_"
COLL = catalog.NAME
SERIES = "api.stable_series"
CLUSTERED = "api.stable_clustered"
CAPPED = "api.stable_capped"
SETUP = "api.capped_setup"
CLIENT = "client.stable_storage"
EXPLICIT = "client.explicit_capped"
BASE_TIME = 4102444800000
ROWS = [{"_id": 1, "time": Millis(BASE_TIME + n), "meta": n} for n in (2, 1)]


def name(case, driver):
    return ("c_" if driver else "w_") + PREFIX + case


def inventory(rule, db, opts, *, kind="collection"):
    row = Contains({"name": COLL, "type": kind, "options": opts})
    request = {"listCollections": 1, "filter": {"name": COLL}}
    return api.command(rule, db, request, placement.cursor([row], db + ".$cmd.listCollections"))


def find(rule, db, key, rows):
    body = {"find": COLL, "sort": {key: 1}}
    return api.command(rule, db, body, placement.cursor(rows, db + "." + COLL))


def series(custom, *, driver):
    case = "custom" if custom else "units"
    db = name(case, driver)
    groups = [measurements.CUSTOM] if custom else [{"granularity": k} for k in ("seconds", "minutes", "hours")]
    series = {**measurements.META, **groups[0]}
    create = {"create": COLL, "timeseries": series, "expireAfterSeconds": 86400}
    steps = [api.command(SERIES, db, create, ok())]

    def inspect(spec, ttl):
        values = {**spec}
        if "granularity" in spec:
            values["bucketMaxSpanSeconds"] = Number(measurements.SPANS[spec["granularity"]], True)
        else:
            values.update({k: Number(spec[k], True) for k in measurements.CUSTOM})
        fields = {"timeseries": Contains(values, ("granularity",) if custom else ())}
        fields["expireAfterSeconds"] = IfPresent("off") if ttl is None else Number(ttl, True)
        steps.append(inventory(SERIES, db, Contains(fields), kind="timeseries"))
        # The published release test checks the backing catalog directly.
        name = "system.buckets." + COLL
        query = {"listCollections": 1, "filter": {"name": name}}
        lifetime = (Contains({}, ("expireAfterSeconds",)) if ttl is None else
                    Contains({"expireAfterSeconds": Number(ttl, True)}))
        row = Contains({"name": name, "options": lifetime})
        steps.append(api.command(SERIES, db, query, placement.cursor([row], db + ".$cmd.listCollections")))

    inspect(series, 86400)
    steps.append(api.command(SERIES, db, {"insert": COLL, "documents": ROWS}, ok(n=len(ROWS))))
    for options in groups[1:]:
        steps.append(api.command(SERIES, db, {"collMod": COLL, "timeseries": options}, ok()))
        series = {**measurements.META, **options}
        inspect(series, 86400)
    for value in (172800, "off"):
        steps.append(api.command(SERIES, db, {"collMod": COLL, "expireAfterSeconds": value}, ok()))
        inspect(series, None if value == "off" else value)
    steps.append(find(SERIES, db, "time", ROWS[::-1]))
    plan = History(PREFIX + case, tuple(steps))
    return api.monitored(plan, CLIENT) if driver else plan


def clustered(ttl, *, driver):
    case = "clustered_ttl" if ttl else "clustered"
    db = name(case, driver)
    template = {"key": {"_id": 1}, "name": "chronological", "unique": True, "v": 2}
    opts = {"clusteredIndex": template}
    stored = {"clusteredIndex": Contains(template)}
    if ttl:
        opts["expireAfterSeconds"] = 86400
        stored["expireAfterSeconds"] = Number(86400, True)
    rows = [{"_id": Millis(BASE_TIME + n), "position": n} for n in (3, 2, 1)]
    index = catalog.index(template, clustered=True)
    steps = [api.command(CLUSTERED, db, {"create": COLL, **opts}, ok()),
             inventory(CLUSTERED, db, Contains(stored, () if ttl else ("expireAfterSeconds",))),
             api.command(CLUSTERED, db, {"listIndexes": COLL}, placement.cursor([index], db + "." + COLL)),
             api.command(CLUSTERED, db, {"insert": COLL, "documents": rows}, ok(n=len(rows))),
             find(CLUSTERED, db, "_id", rows[::-1])]
    plan = History(PREFIX + case, tuple(steps))
    return api.monitored(plan, CLIENT) if driver else plan


def capped(*, driver):
    db = name("capped", driver)
    # The required size field is excluded under strict v1. The client
    # sends the subsequent version parameters explicitly in each body.
    initial = {"create": COLL, "capped": True, "size": 8192, "max": 2, "$db": db}
    steps = [Step((*WIRE, SETUP), initial, ok())]

    def inspect(size, maximum):
        stored = Contains({"capped": True, "size": Number(size, True), "max": Number(maximum, True)})
        steps.append(inventory(CAPPED, db, stored))

    inspect(8192, 2)
    steps.append(api.command(CAPPED, db, {"collMod": COLL, "cappedSize": Long(16384)}, ok()))
    inspect(16384, 2)
    steps.append(api.command(CAPPED, db, {"collMod": COLL, "cappedMax": Long(3)}, ok()))
    inspect(16384, 3)
    rows = [{"_id": i} for i in range(5)]
    for row in rows:
        steps.append(api.command(CAPPED, db, {"insert": COLL, "documents": [row]}, ok(n=1)))
    steps.append(find(CAPPED, db, "_id", rows[-3:]))
    plan = History(PREFIX + "capped", tuple(steps))
    return option_pairs.monitored(plan, EXPLICIT) if driver else plan


def histories(*, driver):
    for flag in (False, True):
        yield series(flag, driver=driver)
        yield clustered(flag, driver=driver)
    yield capped(driver=driver)


def independent(plan, index):
    first = 3 if plan.name.startswith("driver-") and plan.steps[0].command is None else 2
    return first <= index < len(plan.steps)
