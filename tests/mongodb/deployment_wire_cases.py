"""Ordered fields, document sequences, and checksummed deployment commands."""
from bson import BSON

from aggregation_replay import capture_wire, compare_pipeline
from replica_commands_cases import REPLICA, standalone
from sharding_commands_cases import KEY, NS, SHARDING
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import frame


def requests():
    options = {"setUserWriteBlockMode": {"global": False}, "analyzeShardKey": KEY}
    namespaces = {"analyzeShardKey", "mergeChunks", "cleanupOrphaned", "getShardVersion"}
    for name in [*REPLICA, *SHARDING, "isdbgrid", "listShards"]:
        value = NS if name in namespaces else ("example" if name == "getDatabaseVersion" else 1)
        base = [(name, value), *options.get(name, {}).items()]
        for i, extra in enumerate([
            [(name, value)], [("help", False), ("help", True)], [("help", "yes")],
            [("comment", rawdoc([("x", 1), ("x", 2)]))], [("maxTimeMS", 0), ("maxTimeMS", -1)],
            [("unknown", 1), ("unknown", 2)], [("readConcern", rawdoc([("level", "local"), ("level", "bad")]))],
        ]):
            data = rawdoc([*base, *extra, ("$db", "admin")]).raw
            for flags in [0, 1]:
                yield f"raw-{name}-{i}-{flags}", frame(data, flags)
        for i, opts in enumerate([
            {}, {"help": True}, {"maxTimeMS": -1}, {"apiVersion": "2"}, {"lsid": {}},
            {"$readPreference": {"mode": "bad"}}, {"writeConcern": {"w": 2}},
        ]):
            data = BSON.encode({**dict(base), **opts, "$db": "admin"})
            for j, seq in enumerate([("extra", []), ("unknown", [{"x": 1}]), ("comment", [])]):
                yield f"seq-{name}-{i}-{j}", frame(data, j % 2, sequence=seq, before=j == 1)
        for flag in [2, 3]:
            yield f"silent-{name}-{flag}", frame(BSON.encode({**dict(base), "$db": "admin"}), flag)
    for name, field, value in [
        ("getDefaultRWConcern", "inMemory", False),
        ("setDefaultRWConcern", "defaultWriteConcern", {"w": 1}),
        ("setDefaultRWConcern", "defaultReadConcern", {"level": "local"}),
        ("setUserWriteBlockMode", "global", False),
        ("analyzeShardKey", "key", {"a": 1}),
        ("cleanupOrphaned", "startingFromKey", {"a": 1}),
    ]:
        for i, duplicate in enumerate([value, None, 1, "invalid", {}]):
            command = [(name, NS if name in namespaces else 1), (field, value), (field, duplicate), ("$db", "admin")]
            yield f"option-{name}-{field}-{i}", frame(rawdoc(command).raw, 1)


def capture(address, client):
    standalone(address, client)
    return capture_wire(address, requests())


def deployment_wire_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
