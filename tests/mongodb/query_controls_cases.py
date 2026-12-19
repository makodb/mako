"""Standalone command parsing for query settings and sampling."""
from bson import Binary, Decimal128, Int64

from aggregation_replay import capture_commands, compare_pipeline

DB = "query_controls_probe"
SET = "setQuerySettings"
REMOVE = "removeQuerySettings"
ANALYZE = "configureQueryAnalyzer"
SAMPLE = {"find": "c", "filter": {"k": 1}, "$db": DB}
HINT = {"ns": {"db": DB, "coll": "c"}, "allowedIndexes": [{"k": 1}, "by_name"]}
VALID = {SET: SAMPLE, "settings": {"indexHints": HINT}}
TYPES = [None, False, True, 0, Int64(3), 1.5, Decimal128("1.0"), [], [1], {}, "bad", "", Binary(b"data")]


def envelope():
    return [
        {}, {"help": True}, {"help": None}, {"help": 1}, {"help": False}, {"help": "bad"},
        {"apiVersion": "2"}, {"apiStrict": True}, {"apiVersion": "1", "apiStrict": True},
        {"apiVersion": "1", "apiStrict": False}, {"apiVersion": "1", "apiDeprecationErrors": True},
        {"comment": {"note": "client"}}, {"unknown": True}, {"unknown": None},
        *[{"maxTimeMS": value} for value in [0, 2**33, 0.5, "x", -1, None, 45000]],
        *[{"readConcern": value} for value in [None, 1, {}, {"level": "no"}, {"level": "local"},
                                               {"level": "majority"}, {"level": "snapshot"}, {"level": "available"}]],
        *[{"writeConcern": value} for value in [None, {}, 1, {"w": 1}, {"w": 0}]],
        {"writeConcern": {}, "help": True}, {"readConcern": 1, "help": True}, {"maxTimeMS": -2, "help": True},
        {"writeConcern": {}, "readConcern": {"level": "majority"}}, {"unknown": 1, "help": True},
    ]


def cases():
    for base in [VALID, {REMOVE: SAMPLE}, {ANALYZE: DB + ".c", "mode": "off"}]:
        name = next(iter(base))
        for target in ["admin", DB]:
            for i, extra in enumerate(envelope()):
                yield f"{name}-envelope-{target}-{i}", [], {**base, **extra, "$db": target}
        for i, value in enumerate([
            *TYPES, SAMPLE, {"aggregate": "c", "pipeline": [], "$db": DB}, {"distinct": "c", "key": "x"},
            {"x": 2}, Binary(bytes(16), 4), "c", DB + ".c", "a.b.c", "a.", ".bad", "d..c", "a.b\x00c",
            "ab", "0" * 63, "0" * 64, "A" * 64, "a" * 65, "x" * 64, "0" * 128,
        ]):
            for j, more in enumerate([{}, base, {**base, "help": True}, {**base, "unknown": 1}]):
                yield f"{name}-selector-{i}-{j}", [], {name: value, **{k: v for k, v in more.items() if k != name}}
    for i, settings in enumerate([
        *TYPES, {"queryFramework": "classic"}, {"queryFramework": "sbe"}, {"reject": True, "comment": {}},
        {"indexHints": [HINT, HINT]}, {"indexHints": [HINT, True]},
        *[{k: v} for k in ["reject", "comment", "queryFramework", "indexHints", "extra"] for v in TYPES],
        *[{"indexHints": {k: v}} for k in ["ns", "allowedIndexes", "unknown"] for v in [*TYPES, ["x"], [{}]]],
        *[{"indexHints": {**HINT, "ns": ns}} for ns in [*TYPES, {"db": DB}, {"coll": "c"},
                                                       {"db": None, "coll": None}, {"db": 3}, {"coll": True}, {"x": 1}]],
        *[{"indexHints": {**HINT, "allowedIndexes": ix}} for ix in [*TYPES, [None], ["a", 1], [{}], [{"x": 0}],
                                                                   ["one", {"k": -1}], [{"$natural": 1}]]],
        {"indexHints": [{**HINT, "extra": 2}]},
        {"unknown": True, "reject": 1}, {"reject": 1, "queryFramework": "bad"},
    ]):
        yield f"settings-{i}", [], {SET: SAMPLE, "settings": settings}
    for key in ["mode", "samplesPerSecond", "sampleRate", "samplingRate", "config", "comment"]:
        for i, value in enumerate([*TYPES, "full", "off", "OFF", -1, 0.25, 1000000]):
            yield f"analyzer-{key}-{i}", [], {ANALYZE: DB + ".c", "mode": "full", key: value}


def capture(address, client):
    return capture_commands(address, client, "admin", cases())


def query_controls_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
