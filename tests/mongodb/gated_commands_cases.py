"""8.0 Community registration and validation with optional services disabled."""
from itertools import product

from bson import BSON, Binary, Decimal128, Int64

from aggregation_replay import capture_commands, capture_wire, compare_pipeline
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import frame

NAMES = ("analyze", "setProfilingFilterGlobally", "getChangeStreamState",
         "setChangeStreamState", "listDatabasesForAllTenants")
OPTIONS = [
    {}, {"x": 1}, {"x": None}, {"apiVersion": "1", "apiStrict": True}, {"apiVersion": "2"},
    {"apiVersion": "1", "apiDeprecationErrors": True}, {"apiStrict": True},
    {"help": True}, {"help": False}, {"help": 1}, {"help": "always"},
    {"help": True, "x": True}, {"help": True, "maxTimeMS": -1},
    {"writeConcern": {"w": 1}}, {"writeConcern": {"w": "majority"}}, {"writeConcern": 42},
    {"readConcern": {"level": "local"}}, {"readConcern": {"level": "majority"}},
    {"readConcern": {"level": "available"}}, {"readConcern": 42}, {"maxTimeMS": -1},
    {"maxTimeMS": "bad"}, {"comment": {"check": True}}, {"filter": True}, {"filter": "unset"},
    {"filter": {}}, {"enabled": 1}, {"nameOnly": True}, {"authorizedDatabases": True},
    {"key": "k"}, {"sampleRate": 0.5}, {"sampleSize": 10}, {"remove": True},
    {"$readPreference": {"mode": "secondary"}}, {"$readPreference": "primary"},
]


def base(name):
    cmd = {name: "rows" if name == "analyze" else 1}
    if name == "setChangeStreamState":
        cmd["enabled"] = True
    return cmd


def commands():
    values = [None, 0, 1, True, False, "txt", {}, [], {"$bad": True}, 1.5, -1, Decimal128("0.75")]
    for name in NAMES:
        cmd = base(name)
        for i, opts in enumerate(OPTIONS):
            yield f"{name}-options-{i}", [], {**cmd, **opts}
        targets = [1, None, "", {}, "a.b", ".bad", False, "rows", "a\0b", [], Binary(b"u"*16, 4)]
        for i, (target, ask_help) in enumerate(product(targets, (True, False))):
            yield f"{name}-target-{i}", [], {**cmd, name: target, "help": ask_help, "$db": "shop"}
    for i, item in enumerate(values):
        yield f"enabled-{i}", [], {"setChangeStreamState": 1, "enabled": item}
        for key in ["filter", "nameOnly", "authorizedDatabases"]:
            yield f"tenants-{key}-{i}", [], {"listDatabasesForAllTenants": 1, key: item}
        yield f"key-{i}", [], {"analyze": "rows", "key": item}
    for i, opts in enumerate([{}, {"help": True}, {"foo": 1}, {"help": True, "enabled": None}]):
        yield f"missing-{i}", [], {"setChangeStreamState": 1, **opts}
    for key in ["sampleRate", "sampleSize", "numberBuckets"]:
        for i, value in enumerate(values + [
                0.5, -0.5, 1.999, -2.1, 1e16, 1e100, -1e100, float("nan"), float("inf"), float("-inf"),
                Decimal128("1.5"), Decimal128("-4.25"), Decimal128("NaN"), Decimal128("0"),
                Decimal128("1E300"), Int64(123456789101112), Int64(2**63-1), Int64(-(2**63))]):
            yield f"{key}-{i}", [], {"analyze": "rows", key: value, "$db": "shop"}
    yield "both-samples", [], {"analyze": "rows", "key": "x", "sampleRate": 1, "sampleSize": 5}
    yield "field-precedence", [], {"analyze": 2, "key": False, "help": True}


def wire_cases():
    for name in NAMES:
        cmd = base(name)
        for key, a, b in [(name, cmd[name], 1), ("enabled", True, False), ("key", "s", "t"),
                          ("filter", {}, {}), ("nameOnly", True, False), ("sampleSize", 1, 2),
                          ("sampleRate", 0.1, 0.6), ("unknown", 1, 1), ("apiStrict", False, True),
                          ("help", False, True), ("$db", "admin", "admin")]:
            data = [(k, v) for k, v in cmd.items() if k != key]
            if key == name:
                data.insert(0, (key, a))
            else:
                data.append((key, a))
            data.append((key, b))
            if key != "$db":
                data.append(("$db", "admin"))
            yield f"{name}-dup-{key}", frame(rawdoc(data).raw)
        for i, (before, checksum, help_requested) in enumerate(product([True, False], [0, 1], [True, False])):
            data = BSON.encode({**cmd, "help": help_requested, "$db": "admin"})
            yield f"{name}-sequence-{i}", frame(data, checksum, sequence=("extra", [{}]), before=before)


def capture(address, client):
    return (capture_commands(address, client, "admin", commands()) +
            capture_wire(address, wire_cases()))


def gated_commands_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)


def topology(address):
    """Compare member and router replies with causal metadata removed."""
    from retry_writes import send
    from transaction_generic_wire_cases import exchange

    results = []

    def observe(case, reply):
        results.append((case, reply["ok"], reply.get("code"), reply.get("codeName"),
                        reply.get("errmsg"), reply.get("help")))

    for name in NAMES:
        for i, opts in enumerate(OPTIONS):
            observe((name, i), send(address, {**base(name), **opts, "$db": "admin"}))
        for db, ask_help in product(["shop", "local"], [True, False]):
            observe((name, db, ask_help), send(address, {**base(name), "help": ask_help, "$db": db}))
    for case, encoded in wire_cases():
        exchange_result = exchange(address, encoded)
        assert not exchange_result["closed"], case
        command, ping = exchange_result["replies"]
        assert BSON(bytes.fromhex(ping["reply"])).decode()["ok"] == 1
        observe(case, BSON(bytes.fromhex(command["reply"])).decode())
    return results
