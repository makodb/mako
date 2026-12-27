"""Time-series collMod windows, expiry, namespace restrictions and atomicity."""
from bson import Decimal128, Int64

from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline, normalize_collection_uuids
from timeseries_catalog_cases import BUCKET, META, ROUND, SPAN, STRICT, TIME, WEAK, definitions

DB = "timeseries_changes"
UNITS = ["seconds", "minutes", "hours"]


def window(value):
    if isinstance(value, str):
        return {"granularity": value}
    return {SPAN: value, ROUND: value}


def inputs():
    yield from [None, [], True, 123, "", {}, TIME, META, {"metaField": "site"}, {"other": True}]
    for key in ["granularity", SPAN, ROUND]:
        for value in [None, False, [], {}, "", "hour", 0, -1, 60, 3600, 31536001]:
            yield {key: value}
    for unit in UNITS:
        for other in [{SPAN: 1}, {SPAN: 3600}, {ROUND: 3600}, window(3600), window(86400)]:
            yield {**window(unit), **other}
    yield {SPAN: 10, ROUND: 60}
    yield {SPAN: Int64(3600), ROUND: Decimal128("3600.7")}


def grammar():
    yield "create", [], {"create": "c", "timeseries": META}
    for i, spec in enumerate(inputs()):
        for j, api in enumerate([{}, STRICT]):
            yield f"input-{i}-{j}", [], {"collMod": "c", "timeseries": spec, **api}
    yield "ordinary", [], {"create": "ordinary"}
    yield "view", [], {"create": "view", "viewOn": "ordinary"}
    for name in ["ordinary", "missing", "view", "c", BUCKET + "c"]:
        for i, opts in enumerate([
            {}, {"timeseries": {}}, {"timeseries": window("hours")}, {"timeseries": {SPAN: 3600}},
            {"timeseries": window("minutes"), "expireAfterSeconds": 60},
            {"timeseries": window("minutes"), "validator": {}},
            {"timeseries": window("minutes"), "index": {"name": "site_1_at_1", "hidden": True}},
        ]):
            yield f"target-{name}-{i}", [], {"collMod": name, **opts}
    for name in ["c", BUCKET + "c"]:
        for i, opts in enumerate([
            {"validator": {}}, {"validationLevel": "strict"}, {"validationAction": "warn"},
            {"pipeline": []}, {"viewOn": "base"}, {"viewOn": "base", "pipeline": []},
        ]):
            yield f"invalid-{name}-{i}", [], {"collMod": name, **opts}
    for i, before in enumerate(UNITS + [1, 60, 100, 3600, 3601, 86400, 2592000]):
        for j, after in enumerate(UNITS + [1, 60, 100, 3600, 3601, 86400, 2592000, 31536000]):
            name = f"change_{i}_{j}"
            yield name, [{"create": name, "timeseries": {**TIME, **window(before)}}], {
                "collMod": name, "timeseries": window(after)}


def changes():
    for value in [None, {}, [], "off", "invalid", -1, 0, 300, 300.8, Decimal128("601"), Int64(1)]:
        yield {"expireAfterSeconds": value}
    for value in [1, 3600, "seconds", "minutes", "hours", 86400, 2592000, 3000000]:
        yield {"timeseries": window(value)}
    yield {"expireAfterSeconds": "off"}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            records = capture_commands(address, client, DB, grammar())
            for i, options in enumerate([
                {"timeseries": META}, {"timeseries": {**TIME, **window(1)}, "expireAfterSeconds": 90},
                {"timeseries": {**META, **window("minutes")}, "collation": WEAK},
            ]):
                name = f"meter{i}"
                records += capture_commands(address, client, DB, [(name, [], {"create": name, **options})])
                for j, opts in enumerate(changes()):
                    api = STRICT if j % 2 else {}
                    label = f"{name}-{j}"
                    records += capture_commands(address, client, DB, [
                        (label, [], {"collMod": name, **opts, **api}),
                    ])
                    records += capture_pipeline(address, client, DB, [], definitions(DB, name, label))
            return normalize_collection_uuids(records)
        finally:
            conn.drop_database(DB)


def timeseries_changes_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
