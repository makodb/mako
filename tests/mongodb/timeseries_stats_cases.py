"""Time-series bucket statistics through both namespaces and the pipeline source."""
from datetime import timedelta
from time import sleep

from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline, run
from clustered_metrics_cases import normalize
from timeseries_catalog_cases import META, TIME, STRICT, BUCKET
from timeseries_deletes_cases import delete, entry
from timeseries_measurements_cases import START

DB = "timeseries_stats"
FIELDS = {"$replaceWith": {
    "ns": "$ns", "count": "$count", "size": "$storageStats.size",
    "series": "$storageStats.timeseries", "ordinary": "$storageStats.count",
    "avg": "$storageStats.avgObjSize", "indexes": "$storageStats.nindexes",
    "factor": "$storageStats.scaleFactor", "builds": "$storageStats.indexBuilds",
    "capped": "$storageStats.capped", "orphans": "$storageStats.numOrphanDocs",
}}


def measure(i, seconds=0, site=0, n=1):
    return {"_id": i, "at": START + timedelta(seconds=seconds), "site": site, "n": n}


def phases(name, series):
    def add(*docs):
        return {"insert": name, "documents": list(docs)}

    yield "empty", [{"create": name, "timeseries": series}]
    yield "bad", [{"insert": name, "documents": [{"at": "bad"}]}]
    yield "one", [add(measure(0))]
    yield "more", [add(measure(1, 2), measure(2, 3))]
    yield "late", [add(measure(3, 1))]
    yield "group", [add(measure(4, 4, 1), measure(5, 5, 1), measure(6, 6, 2))]
    yield "schema", [add(measure(7, 7, n="changed"))]
    yield "forward", [add(measure(8, 3670))]
    yield "partial", [delete(name, entry({"_id": 1}))]
    yield "whole", [delete(name, entry())]
    yield "again", [add(measure(9))]
    yield "replace", [{"drop": name}, {"create": name, "timeseries": series}]
    yield "multi", [add(*(measure(i, i, i % 3) for i in range(18)))]
    yield "modify", [{"createIndexes": name, "indexes": [{"name": "readings", "key": {"n": 1}}]}]
    yield "drop-index", [{"dropIndexes": name, "index": "readings"}]
    reset = [{"drop": name}, {"create": name, "timeseries": series}]
    yield "reset", reset + [add(measure(1, 10))]
    yield "next-hour", [add(measure(2, 3610))]
    yield "previous", [add(measure(3, 5))]
    yield "previous-more", [add(measure(4, 2))]
    yield "older", [add(measure(5, -5500))]
    yield "archived", [add(measure(6, 8))]
    yield "cross", [add(measure(7, 3620))]
    yield "schema-batch", reset + [add(*(measure(i, i, n="x" if i % 2 else i) for i in range(6)))]
    yield "full", reset + [add(*(measure(i, i) for i in range(1000)))]
    yield "overflow", [add(measure(1000, 1000))]
    yield "next", [add(measure(1001, 1001))]
    if series == META:
        yield "no-index", reset + [{"dropIndexes": name, "index": "site_1_at_1"}, add(measure(1))]
        yield "removed", [delete(name, entry())]
        yield "cold", [add(measure(2))]
        yield "changed", [{"update": name, "updates": [
            {"q": {"site": 0}, "u": {"$set": {"site": 1}}, "multi": True},
        ]}]
        yield "new-site", [add(measure(3, site=1))]
    else:
        yield "time-index", reset + [
            {"createIndexes": name, "indexes": [{"name": "at", "key": {"at": 1}}]}, add(measure(1)),
        ]
        yield "late-hour", [add(measure(2, 3700))]
        yield "back-index", [add(measure(3, 1))]
        yield "append-index", [add(measure(4, 2))]


def commands(label, name):
    for i, source in enumerate([name, BUCKET + name]):
        for j, args in enumerate([{}, {"scale": 7}, {"scale": 1024}, {"verbose": True},
                                  {"numericOnly": True}, {"waitForLock": True}, STRICT]):
            op = "collStats" if j % 2 == 0 else "collstats"
            yield f"{label}-stats{i}-{j}", [], {op: source, **args}
        for j, args in enumerate([{}, {"estimate": True}]):
            yield f"{label}-bytes{i}-{j}", [], {"dataSize": f"{DB}.{source}", **args}


def stages(label, name):
    for i, source in enumerate([name, BUCKET + name]):
        for j, opts in enumerate([{}, {"count": {}}, {"storageStats": {}},
                                  {"storageStats": {"scale": 7}, "count": {}},
                                  {"storageStats": {"numericOnly": True}},
                                  {"storageStats": {"waitForLock": False}, "count": {}}]):
            pipe = [{"$collStats": opts}, FIELDS]
            yield f"{label}-pipe{i}-{j}", aggregate(pipe, j % 3, source), []
    yield label + "-logical", aggregate([{"$count": "rows"}], 1, name), []


def snapshot(db, command, between):
    result = run(db, command, between)
    options = command["pipeline"][0].get("$collStats", {})
    if options.get("storageStats", {}).get("waitForLock") is not False:
        return result
    # The nonblocking request may return just the namespace while a writer
    # holds the catalog. Retry that exact shape to compare the idle result.
    name = command["aggregate"]
    names = {name, BUCKET + name.removeprefix(BUCKET)}
    for delay in (0.001, 0.004, 0.016, 0.064, 0.128):
        if not any(result == {"ok": 1.0, "batches": [1], "rows": [{"ns": f"{db.name}.{n}"}]}
                   for n in names):
            break
        # Give a contending writer a chance to release the catalog gate.
        # A partial metrics row or an error is never eligible for retry.
        sleep(delay)
        result = run(db, command, between)
    return result


def capture(address, client):
    records = []
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            for k, series in enumerate([META, TIME]):
                name = f"s{k}"
                for part, changes in phases(name, series):
                    label = name + "-" + part
                    cases = [(f"{label}-step-{j}", [], cmd) for j, cmd in enumerate(changes)]
                    cases.extend(commands(label, name))
                    for record in capture_commands(address, client, DB, cases, normalize):
                        record["normalizeMetrics"] = True
                        records.append(record)
                    records += capture_pipeline(address, client, DB, [], stages(label, name), execute=snapshot)
            return records
        finally:
            conn.drop_database(DB)


def timeseries_stats_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
