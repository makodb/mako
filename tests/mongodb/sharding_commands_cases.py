"""Sharding-state and shard-only command behavior on a standalone server."""
from aggregation_replay import capture_commands, compare_pipeline
from replica_commands_cases import envelopes, standalone

SHARDING = [
    "shardingState", "getShardMap", "flushRouterConfig", "cleanupOrphaned", "mergeChunks", "analyzeShardKey",
    "getDatabaseVersion", "getShardVersion",
]
NS = "shard_commands.data"
KEY = {"key": {"a": 1}}


def operations():
    yield from envelopes(SHARDING, {
        "mergeChunks": (NS, {"bounds": [{"a": 1}, {"a": 5}]}),
        "cleanupOrphaned": (NS, {"startingFromKey": {"a": 1}}),
        "analyzeShardKey": (NS, KEY),
        "getDatabaseVersion": ("shard_commands", {}),
        "getShardVersion": (NS, {"fullMetadata": True}),
    })
    for name in SHARDING:
        for i, ns in enumerate(["", "db", ".a", "db.", "db..c", "a.b.c", "admin.$cmd", "db.$c",
                                "$foo.bar", "a b.c", "a/b.c", "db.a\0b", "a" * 65 + ".c"]):
            for j, extra in enumerate([{}, {"help": True}]):
                opts = KEY if name == "analyzeShardKey" else {}
                yield f"ns-{name}-{i}-{j}", [], {name: ns, **opts, **extra}
    for i, pattern in enumerate([
        {"a": 0}, {"a": -1}, {"a": "hashed"}, {"a": "text"}, {"a": "hashed", "b": "hashed"},
        {"a": 1, "a.x": 1}, {"a": True}, {"a": 1.1}, {"": 1}, {"a..x": 1}, {"$a": 1},
        {"_id": 1}, {"a": 1, "b": "hashed"}, {"x.$a": 1}, {"x.": 1}, {".x": 1},
    ]):
        for help_requested in [True, False]:
            yield f"key-{i}-{help_requested}", [], {
                "analyzeShardKey": NS, "key": pattern, "help": help_requested,
            }
    for field in ["sampleRate", "sampleSize"]:
        for i, value in enumerate([0.5, 1.5, -1.5, 200, 2.0, 0.0001, 1]):
            yield f"sample-{field}-{i}", [], {"analyzeShardKey": NS, **KEY, field: value}
    for i, opts in enumerate([
        {"sampleRate": .2, "sampleSize": 100},
        {"keyCharacteristics": False, "readWriteDistribution": False},
        {"keyCharacteristics": False, "sampleSize": 100},
    ]):
        yield f"combination-{i}", [], {"analyzeShardKey": NS, **KEY, **opts}
    values = [None, 0, -1, 1.0, True, False, {}, {"a": 1}, [], [1], "bad"]
    for name, fields in [
        ("analyzeShardKey", ["key", "keyCharacteristics", "readWriteDistribution", "sampleRate",
                             "sampleSize", "readConcern", "collation", "force", "splitPoints"]),
        ("cleanupOrphaned", ["startingFromKey", "secondaryThrottle", "writeConcern", "maxTimeMS"]),
        ("mergeChunks", ["bounds", "shardName", "epoch"]),
        ("getDatabaseVersion", ["fullMetadata", "db", "flush"]),
        ("getShardVersion", ["fullMetadata", "flush", "forceRefresh"]),
    ]:
        yield f"bare-{name}", [], {name: NS}
        for field in fields:
            for i, value in enumerate(values):
                opts = KEY if name == "analyzeShardKey" and field != "key" else {}
                for j, extra in enumerate([{}, {"help": True}]):
                    yield f"opt-{name}-{field}-{i}-{j}", [], {name: NS, **opts, field: value, **extra}


def capture(address, client):
    standalone(address, client)
    return capture_commands(address, client, "admin", operations())


def sharding_commands_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
