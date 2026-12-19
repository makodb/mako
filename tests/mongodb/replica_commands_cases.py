"""Replica command admission and typed options against a standalone server."""
from bson import Int64, Timestamp
from pymongo.errors import OperationFailure
from pymongo.server_api import ServerApi

from aggregation_replay import capture_commands, compare_pipeline

DB = "replica_commands"
REPLICA = [
    "replSetAbortPrimaryCatchUp", "replSetFreeze", "replSetGetConfig", "replSetGetRBID",
    "replSetGetStatus", "replSetHeartbeat", "replSetInitiate", "replSetMaintenance",
    "replSetReconfig", "replSetRequestVotes", "replSetResizeOplog", "replSetStepDown",
    "replSetStepUp", "replSetSyncFrom", "replSetUpdatePosition", "appendOplogNote",
    "getDefaultRWConcern", "setDefaultRWConcern", "setUserWriteBlockMode",
]
STRICT = {"apiVersion": "1", "apiStrict": True}


def standalone(address, client):
    with client(address) as conn:
        hello = conn.admin.command("hello")
        assert "setName" not in hello and "isreplicaset" not in hello and hello.get("msg") != "isdbgrid"


def envelopes(names, base=None):
    for name in names:
        first, options = (base or {}).get(name, (1, {}))
        for database in ["admin", DB]:
            for i, extra in enumerate([
                {}, {"help": True}, {"help": False}, {"help": 1}, {"help": "yes"},
                {"comment": {"test": True}}, {"unknownOption": 1},
                STRICT, {"apiVersion": "1"}, {"apiVersion": "2"}, {"apiStrict": False},
                {"maxTimeMS": -1}, {"maxTimeMS": 0}, {"maxTimeMS": "bad"},
                {"writeConcern": {}}, {"writeConcern": {"w": 1}}, {"writeConcern": {"w": 2}},
                {"readConcern": {"level": "local"}}, {"readConcern": {"level": "majority"}},
                {"readConcern": {"level": "snapshot"}}, {"readConcern": {"level": "bad"}},
                {"help": True, "writeConcern": {"w": 1}}, {"help": True, **STRICT},
                {"$readPreference": {"mode": "secondaryPreferred"}},
            ]):
                yield f"options-{name}-{database}-{i}", [], {name: first, **options, **extra, "$db": database}
        for i, value in enumerate([0, -1, None, True, False, .5, Int64(33), "abc", "", {}, [], [1]]):
            yield f"type-{name}-{i}", [], {name: value, **options, "$db": "admin"}


def operations():
    yield from envelopes(REPLICA, {
        "replSetInitiate": ({"_id": "rs", "members": [{"_id": 0, "host": "localhost:27017"}]}, {}),
        "replSetReconfig": ({"_id": "rs", "members": []}, {"force": True}),
        "replSetFreeze": (0, {}),
        "replSetStepDown": (10, {"secondaryCatchUpPeriodSecs": 1}),
        "replSetSyncFrom": ("localhost:27017", {}),
        "replSetMaintenance": (False, {}),
        "replSetResizeOplog": (1, {"size": 1024}),
        "appendOplogNote": (1, {"data": {"value": 1}}),
        "setUserWriteBlockMode": (1, {"global": False}),
    })
    values = [None, False, True, 0, -1, 1., "", "majority", [], {}, {"level": "majority"}, {"w": 1}]
    for name, fields in [
        ("replSetGetConfig", ["commitmentStatus", "includeNewlyAdded"]),
        ("replSetGetStatus", ["initialSync", "initialSyncId"]),
        ("replSetStepDown", ["force", "secondaryCatchUpPeriodSecs"]),
        ("replSetResizeOplog", ["size", "minRetentionHours"]),
        ("appendOplogNote", ["data", "maxClusterTime"]),
        ("getDefaultRWConcern", ["inMemory", "global"]),
        ("setDefaultRWConcern", ["defaultReadConcern", "defaultWriteConcern"]),
        ("setUserWriteBlockMode", ["global"]),
    ]:
        yield f"bare-{name}", [], {name: 1}
        for field in fields:
            for i, value in enumerate(values):
                for j, opts in enumerate([{}, {"help": True}]):
                    yield f"{name}-{field}-{i}-{j}", [], {name: 1, field: value, **opts}
    for name in ["getDefaultRWConcern", "setDefaultRWConcern", "appendOplogNote", "replSetGetStatus"]:
        for i, concern in enumerate([None, 1, [], {"level": "available"}, {"level": "linearizable"},
                                     {"afterClusterTime": Timestamp(10, 2)}, {"unknown": 1}]):
            yield f"read-{name}-{i}", [], {name: 1, "readConcern": concern}
            if name == "setDefaultRWConcern":
                yield f"default-read-{i}", [], {name: 1, "defaultReadConcern": concern}
        for i, concern in enumerate([None, 1, [], {"w": 0}, {"w": 2}, {"w": "majority"}, {"w": "abc"},
                                     {"j": True}, {"w": -1}, {"wtimeout": 100}, {"unknown": 1}]):
            yield f"write-{name}-{i}", [], {name: 1, "writeConcern": concern}
            if name == "setDefaultRWConcern":
                yield f"default-write-{i}", [], {name: 1, "defaultWriteConcern": concern}


def capture(address, client):
    standalone(address, client)
    return capture_commands(address, client, "admin", operations())


def replica_commands_cases(addresses, client):
    checks = compare_pipeline(addresses, client, capture)
    for address in addresses:
        for strict in [False, True]:
            opts = {"server_api": ServerApi("1", strict=True)} if strict else {}
            with client(address, **opts) as conn:
                for name in ["replSetGetConfig", "replSetGetStatus"]:
                    try:
                        conn.admin.command(name)
                    except OperationFailure as err:
                        assert err.code == (323 if strict else 76)
                    else:
                        raise AssertionError("standalone server advertised a replica set")
    return checks + 4
