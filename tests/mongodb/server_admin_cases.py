"""Standalone lifecycle, log diagnostics and egress connection commands."""
import json
from bson import BSON, Decimal128, Int64

from aggregation_replay import capture_commands, capture_wire, compare_pipeline
from replica_commands_cases import envelopes, standalone, STRICT
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import frame

DB = "server_admin"
NAMES = ["dropConnections", "connPoolStats", "rotateCertificates", "logRotate", "getLog"]
BASE = {"dropConnections": (1, {"hostAndPort": ["localhost:27017"]}), "getLog": ("*", {})}


def operations():
    yield from envelopes(NAMES, BASE)
    # Successful shutdown belongs in the dedicated subprocess test. All
    # ordinary and raw shutdown requests here target a non-admin database.
    for name, changes, command in envelopes(["shutdown"]):
        if command["$db"] != "admin":
            yield name, changes, command
    for key in ("timeoutSecs", "force", "quiesceTimeSecs", "unknown"):
        for i, value in enumerate([True, False, None, 0, -1, 2, 1.5, Int64(2**31), "bad", [], {}, Decimal128("1.3")]):
            for j, options in enumerate([{}, {"help": True}]):
                yield f"shutdown-{key}-{i}-{j}", [], {"shutdown": 1, key: value, **options, "$db": DB}
    for i, opts in enumerate([
        {"help": True}, {"help": True, "force": True}, {"help": True, "timeoutSecs": 1},
        {"help": True, "timeoutSecs": "1"}, {"help": True, "unknown": 1}, STRICT,
        {"writeConcern": {"w": 1}}, {"maxTimeMS": -1}, {"readConcern": {"level": "majority"}},
    ]):
        yield f"shutdown-admin-{i}", [], {"shutdown": 1, **opts}

    for i, value in enumerate([None, True, {}, "host", 1, [1], [{}], [], [None], ["a", False],
                               [None, "b"], ["::", "b"], ["host", "::", {}], ["localhost:1", "a"]]):
        for j, opts in enumerate([{}, {"help": True}, STRICT]):
            yield f"hosts-{i}-{j}", [], {"dropConnections": 1, "hostAndPort": value, **opts}
    addresses = [
        "127.0.0.1:27017", "host", "localhost", "/tmp/a.sock", "[]",
        "[]:7", "[1]", "[::1]", "[::1]:", "[::1]:1",
        "[:1]", "a[b]", "::1", "[::1", "a]",
        "x:y:z", "a:b]", "[z]q:r", "]", "[",
        "[::1]aa", "[abcd]", "[ab]:3", "a:b:c:", "a]7:4",
        "[127.0.0.1]", "a:+01", "a: 1", "a:00002", "a:65535",
        "a:65536", "a:2147483648", "a:18446744073709551616", "a:1A", "a:0x10",
        "a:-1", "a:+", "a:1 ", "a:1\n", "a/",
        "a b", " ", "a\u0000x", "x:3\u0000", "a%40",
        "a:", "a:0", ":0", ":foo", " :3",
        "1:01", "::", ":", "𝄞:3",
    ]
    for i, host in enumerate(addresses):
        yield f"host-{i}", [], {"dropConnections": 1, "hostAndPort": [host]}

    for name in NAMES:
        for key in ("message", "log", "hostAndPort", "showDetails"):
            for i, value in enumerate([True, 0, None, [], {}, "text", ["name"]]):
                first, opts = BASE.get(name, (1, {}))
                yield f"{name}-{key}-{i}", [], {name: first, **opts, key: value}
    for i, value in enumerate(["server", "audit", "all", "log", "global", "startupWarnings", "*",
                               Decimal128("0.5"), False, None, [], {}, ""]):
        yield f"logRotate-{i}", [], {"logRotate": value}
    for i, value in enumerate(["notfound", "about", "server", "unknown", "rs", "a'b", ""]):
        yield f"getLog-{i}", [], {"getLog": value}
    for i, value in enumerate([None, 1, ".bar", "null\x00bad", {}, "unknown"]):
        for j, options in enumerate([{"help": True}, {"unknown": 3}, {"writeConcern": {}}, {}]):
            yield f"getLog-argument-{i}-{j}", [], {"getLog": value, **options}


def wire():
    for name in NAMES + ["shutdown"]:
        target, opts = BASE.get(name, (1, {}))
        database = DB if name == "shutdown" else "admin"
        for i, extra in enumerate([
            [(name, 0)], [("help", 0), ("help", True)], [("comment", 1), ("comment", True)],
            [("unknown", 1), ("unknown", 2)], [("force", False), ("force", True)],
            [("timeoutSecs", 1), ("timeoutSecs", 2)], [("message", "a"), ("message", "b")],
            [("hostAndPort", [])], [("readConcern", rawdoc([("level", "local"), ("level", "bad")]))],
            [("writeConcern", {}), ("writeConcern", {"w": 1})],
        ]):
            command = rawdoc([(name, target), *opts.items(), *extra, ("$db", database)]).raw
            for flags in [0, 1]:
                yield f"raw-{name}-{i}-{flags}", frame(command, flags)
        for i, extra in enumerate([{}, {"help": True}, {"maxTimeMS": -1}, STRICT]):
            command = BSON.encode({name: target, **opts, **extra, "$db": database})
            yield f"sequence-{name}-{i}", frame(command, i % 2, sequence=("extra", [{}]))


def capture(address, client):
    standalone(address, client)
    records = capture_commands(address, client, "admin", operations())
    return records + capture_wire(address, wire())


def logs(address, client):
    with client(address) as conn:
        for name in ["startupWarnings", "global"]:
            result = conn.admin.command({"getLog": name})
            assert list(result) == ["totalLinesWritten", "log", "ok"]
            assert 0 < len(result["log"]) <= min(result["totalLinesWritten"], 1024)
            for line in result["log"]:
                entry = json.loads(line)
                assert all(key in entry for key in ("t", "s", "c", "id", "ctx", "msg")), entry
        assert conn.admin.command({"logRotate": "server"})["ok"] == 1.0
        after = conn.admin.command({"getLog": "global"})
        assert after["totalLinesWritten"] >= result["totalLinesWritten"]
        assert conn.admin.command({"ping": 1})["ok"] == 1.0


def server_admin_cases(addresses, client):
    count = compare_pipeline(addresses, client, capture)
    for address in addresses:
        logs(address, client)
    return count + 1
