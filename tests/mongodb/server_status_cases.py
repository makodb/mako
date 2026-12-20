"""Static validation replies plus measured changes in local server statistics."""
from bson import BSON, Decimal128, Int64

from aggregation_replay import capture_commands, capture_wire, compare_pipeline
from replica_commands_cases import envelopes, standalone, STRICT
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import frame
import server_features

NAMES = ["hostInfo", "top", "serverStatus", "features", "connPoolSync"]
DB = "server_status_tests"
BASE = ["host", "version", "process", "service", "pid", "uptime",
        "uptimeMillis", "uptimeEstimate", "localTime"]
TOP = ["total", "readLock", "writeLock", "queries", "getmore", "insert", "update", "remove", "commands"]


def operations():
    yield from envelopes(NAMES)
    for i, value in enumerate([None, "yes", True, False, 0, 1, -1, Int64(3), 0.5, Decimal128("0"), {}, []]):
        for help_requested in [True, False]:
            yield f"reset-{i}-{help_requested}", [], {"features": 1, "oidReset": value, "help": help_requested}
    for name in NAMES:
        for i, value in enumerate([".bad", "a\0b", 0, "x", True, {}, []]):
            for j, opts in enumerate([{}, {"help": True}, {"unknown": 1}, {"maxTimeMS": -1}]):
                yield f"option-{name}-{i}-{j}", [], {name: value, **opts}
    for i, values in enumerate([(True, True), (1, 1), (1, "yes"), ([], {}), (0, 1), (1, 0)]):
        for j, extra in enumerate([{}, {"help": True}, STRICT, {"maxTimeMS": -1}, {"writeConcern": {}}]):
            yield f"mode-{i}-{j}", [], {"serverStatus": 1, "all": values[0], "none": values[1], **extra}
    for key in ["document", "document.inserted", "cursor", "cursor.open", "commands",
                "commands.insert.total", "commands.find", "unknown"]:
        for i, value in enumerate([False, True, 0, -1, 1, 0.5, [], {}, "abc", None]):
            path = value
            for component in reversed(key.split(".")):
                path = {component: path}
            yield f"exclude-{key}-{i}", [], {"serverStatus": 1, "none": True, "metrics": path}


def wire():
    for i, pair in enumerate([(True, False), (0, 1), (None, True), (True, None)]):
        command = rawdoc([("features", 1), ("oidReset", pair[0]), ("oidReset", pair[1]), ("$db", "admin")])
        yield f"raw-oidReset-{i}", frame(command.raw, 0)
    for name in NAMES:
        for i, extra in enumerate([
            [(name, 0)], [("help", True), ("help", False)], [("comment", 1), ("comment", True)],
            [("unknown", 1), ("unknown", 2)], [("none", 0), ("none", 1), ("all", 1)],
            [("metrics", {"document": 1}), ("metrics", {})],
            [("readConcern", rawdoc([("level", "local"), ("level", "bad")]))],
            [("writeConcern", {}), ("writeConcern", {"w": 1})],
        ]):
            command = rawdoc([(name, 1), *extra, ("$db", "admin")]).raw
            for flags in [0, 1]:
                yield f"raw-{name}-{i}-{flags}", frame(command, flags)
        for i, extra in enumerate([{}, {"help": True}, {"maxTimeMS": -1}, STRICT]):
            command = BSON.encode({name: 1, **extra, "$db": "admin"})
            yield f"sequence-{name}-{i}", frame(command, i % 2, sequence=("extra", [{}]))


def capture(address, client):
    standalone(address, client)
    rows = capture_commands(address, client, "admin", operations()) + capture_wire(address, wire())
    # Counters, host details, PIDs and timestamps belong to live assertions.
    def static(row):
        reply = row["expected"].get("body", row["expected"])
        return "help" in reply or reply["ok"] == 0.0 or list(reply) == ["ok"]
    return [row for row in rows if static(row)]


def stat(conn, **sections):
    return conn.admin.command({"serverStatus": 1, "none": True, **sections})


def diagnostics(conn, reference):
    basic = stat(conn)
    assert list(basic) == BASE + ["ok"], list(basic)
    assert basic["service"] == ["shard"]
    assert basic["version"] == conn.server_info()["version"]
    assert basic["process"] == ("mongod" if reference else "mako-mongodb")
    assert isinstance(basic["pid"], Int64) and basic["pid"] > 0
    assert isinstance(basic["uptime"], float) and basic["uptime"] >= 0
    system = conn[DB].command({"hostInfo": 1})
    assert list(system) == ["system", "os", "extra", "ok"]
    host = system["system"]
    assert host["hostname"] == basic["host"] and host["cpuAddrSize"] == 64
    assert host["numCores"] >= host["numCoresAvailableToProcess"] >= 1
    assert host["memSizeMB"] >= host["memLimitMB"] > 0
    assert system["os"]["type"] == "Linux" and system["extra"]["pageSize"] > 0
    assert list(stat(conn, connections=1, network=1, opcounters=1)) == BASE + [
        "connections", "network", "opcounters", "ok"]
    assert list(stat(conn, unknown=1, mem=1)) == BASE + ["ok"]
    metrics = stat(conn, metrics={"document": {"updated": False}, "commands": False})
    assert list(metrics) == BASE + ["mem", "metrics", "ok"]
    assert list(metrics["metrics"]["document"]) == ["deleted", "inserted", "returned"]
    assert "commands" not in metrics["metrics"]
    default = conn.admin.command({"serverStatus": 1})
    assert default["storageEngine"]["name"] == ("wiredTiger" if reference else "sto-rocksdb")
    assert default["storageEngine"]["persistent"]
    assert default["featureCompatibilityVersion"] == {"major": 8, "minor": 0, "transitioning": 0}
    assert default["connections"]["totalCreated"] >= default["connections"]["current"] >= 1
    assert default["mem"]["resident"] > 0
    assert default["uptimeMillis"] >= basic["uptimeMillis"]
    excluded = conn.admin.command({"serverStatus": 1, "connections": 0, "metrics": 0, "network": 0})
    assert not set(excluded).intersection(("connections", "metrics", "mem", "network"))
    histograms = stat(conn, opLatencies={"histograms": True})["opLatencies"]
    commands = histograms["commands"]
    assert sum(bin["count"] for bin in commands["histogram"]) == commands["ops"] > 0
    return (list(default["opcounters"]), list(default["metrics"]["document"]),
            list(default["connections"]), list(default["network"]["compression"]))


def workload(conn):
    conn.drop_database(DB)
    db = conn[DB]
    admin = conn.admin

    def usage():
        return admin.command({"top": 1})["totals"].get(DB + ".rows")

    def snapshot():
        return stat(conn, metrics=1, opcounters=1, network=1, catalogStats=1, opLatencies=1)

    initial = snapshot()
    db.command({"create": "rows"})
    db.rows.insert_many([{"_id": i, "x": 1} for i in range(5)])
    cursor = db.rows.find().batch_size(2)
    next(cursor)
    opened = snapshot()["metrics"]["cursor"]
    assert opened["open"]["total"] >= 1
    assert len(list(cursor)) == 4
    assert len(list(db.rows.aggregate([{"$match": {"x": 1}}]))) == 5
    assert db.command({"count": "rows"})["n"] == 5
    assert db.rows.distinct("x") == [1]
    db.command({"update": "rows", "updates": [
        {"q": {}, "u": {"$set": {"y": 3}}, "multi": True},
        {"q": {"x": 4}, "u": {"$set": {"z": 4}}},
    ]})
    db.command({"delete": "rows", "deletes": [
        {"q": {"x": 1}, "limit": 1}, {"q": {"y": 1}, "limit": 0},
    ]})
    db.command({"findAndModify": "rows", "query": {"_id": 2}, "remove": True})
    db.rows.create_index("x", name="by_x")
    assert "by_x" in db.rows.index_information()
    final = snapshot()
    assert final["catalogStats"]["collections"] == initial["catalogStats"]["collections"] + 1
    for name in ["bytesIn", "bytesOut", "physicalBytesIn", "physicalBytesOut", "numRequests"]:
        assert final["network"][name] > initial["network"][name]
    for path in ("compressor", "decompressor"):
        assert final["network"]["compression"]["zlib"][path]["bytesIn"] > initial["network"]["compression"]["zlib"][path]["bytesIn"]
    assert final["metrics"]["cursor"]["moreThanOneBatch"] > initial["metrics"]["cursor"]["moreThanOneBatch"]
    for key in ("reads", "writes"):
        assert final["opLatencies"][key]["ops"] > initial["opLatencies"][key]["ops"]
    def changes(path, keys):
        first, last = initial, final
        for name in path:
            first, last = first[name], last[name]
        return {key: last[key] - first[key] for key in keys}

    counters = changes(["opcounters"], ["insert", "update", "delete", "getmore", "query"])
    docs = changes(["metrics", "document"], ["deleted", "inserted", "updated"])
    row = usage()
    assert list(row) == TOP, row
    assert all(list(v) == ["time", "count"] and v["time"] >= 0 for v in row.values())
    totals = {key: val["count"] for key, val in row.items()}
    db.rows.drop()
    assert usage() is None
    return (counters, docs, totals)


def oplog_counters(conn):
    db = conn[DB]
    ns = DB + ".oplog"
    db.create_collection("oplog")
    commands = [
        {"op": "i", "ns": ns, "o": {"_id": 1}},
        {"op": "i", "ns": ns, "o": {"_id": 1, "x": 1}},
        {"op": "u", "ns": ns, "o": {"$set": {"x": 2}}, "o2": {"_id": 2}},
        {"op": "u", "ns": ns, "o": {"$set": {"x": 2}}, "o2": {"_id": 3}, "b": True},
        {"op": "d", "ns": ns, "o": {"_id": 1}},
        {"op": "d", "ns": ns, "o": {"_id": 1}},
        {"op": "d", "ns": ns + "_absent", "o": {"_id": 1}},
        {"op": "c", "ns": DB + ".$cmd", "o": {"create": "oplog"}},
    ]
    fields = ["insertOnExistingDoc", "updateOnMissingDoc", "deleteWasEmpty",
              "deleteFromMissingNamespace", "acceptableErrorInCommand"]

    def snapshot():
        counts = stat(conn, opcounters=True, opcountersRepl=True)
        assert "constraintsRelaxed" not in counts["opcountersRepl"]
        ops = counts["opcounters"]
        relaxed = ops.get("constraintsRelaxed", {})
        if relaxed:
            assert list(relaxed) == fields and all(isinstance(v, Int64) for v in relaxed.values()), relaxed
        return [ops[key] for key in ["insert", "update", "delete"]] + [relaxed.get(key, 0) for key in fields]

    for mode in ["ApplyOps", "InitialSync", "Recovering", "Secondary"]:
        db.oplog.delete_many({})
        before = snapshot()
        reply = db.command({"applyOps": commands, "oplogApplicationMode": mode})
        assert reply["results"] == [True] * len(commands), reply
        delta = [after - prior for prior, after in zip(before, snapshot())]
        expected = [1, 1, 1, 0, 1] if mode == "Secondary" else [0] * 5
        assert delta == [2, 2, 2, *expected], (mode, delta)


def server_status_cases(addresses, client):
    count = compare_pipeline(addresses, client, capture)
    results = []
    for i, address in enumerate(addresses):
        with client(address, compressors="zlib") as conn:
            try:
                results.append((diagnostics(conn, bool(i)), workload(conn), server_features.check(conn)))
                oplog_counters(conn)
            finally:
                conn.drop_database(DB)
    assert results[0] == results[1], results
    return count + 6 + len(results[0][2])
