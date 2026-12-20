"""Zone metadata, placement policy and active balancing on one config shard."""
from bson import Int64, MaxKey, MinKey

from replica_group import poll
from router_chunks import capture, catalog, layout


def tags(conn, ns):
    return [(row["min"], row["max"], row["tag"])
            for row in conn.config.tags.find({"ns": ns}).sort("min")]


def status(conn, ns):
    reply = conn.admin.command({"balancerCollectionStatus": ns})
    return {k: reply[k] for k in ("balancerCompliant", "firstComplianceViolation", "details", "chunkSize")
            if k in reply}


def policy(conn, name):
    row, _ = catalog(conn, name)
    keys = ("maxChunkSizeBytes", "permitMigrations", "enableAutoMerge",
            "defragmentCollection", "defragmentationPhase", "noBalance")
    return {key: row[key] for key in keys if key in row}


def membership(conn, command, checks):
    for name in ("addShardToZone", "removeShardFromZone"):
        for item in [{name: 1}, {name: "config"}, {name: "config", "zone": 3},
                     {name: "missing", "zone": "west"}]:
            command(item)
        query = {name: "config", "zone": "trial"}
        command(query, "shop")
        command({**query, "other": 2})
        command({**query, "writeConcern": {"w": 1}})
        command(query)
        command(query)
    for zone in ("west", "east", "west"):
        command({"addShardToZone": "config", "zone": zone})
    checks.append(conn.config.shards.find_one()["tags"])
    ns = "shop.future"
    for lo, hi, zone in [(1, 3, "missing"), (1, 3, "west"), (1, 3, "west"), (3, 6, "east"),
                         (1, 3, "east"), (2, 4, "east"), (0, 2, "west"), (3, 3, "east"),
                         (6, 5, "west"), (0, 3, None), (1, 3, None)]:
        command({"updateZoneKeyRange": ns, "min": {"x": lo}, "max": {"x": hi}, "zone": zone})
        checks.append(tags(conn, ns))
    command({"removeShardFromZone": "config", "zone": "east"})
    command({"shardCollection": ns, "key": {"x": 1}})
    checks.append(layout(conn, "future"))
    command({"renameCollection": ns, "to": "shop.placed"})
    checks.extend([tags(conn, ns), tags(conn, "shop.placed")])
    conn.shop.placed.drop()
    assert not tags(conn, "shop.placed")


def bounds(conn, command, checks):
    for name, key in [("zonecompound", {"x": 1, "y": 1}), ("zonehash", {"x": "hashed"})]:
        ns = "shop." + name
        command({"shardCollection": ns, "key": key})
        for lo, hi in [({"x": 1}, {"other": 2}), ({"x": 2, "y": 1}, {"x": 3}),
                       ({"x": 1}, {"x": 4}), ({"x": Int64(5)}, {"x": Int64(7)}),
                       ({"x": [8]}, {"x": [9]}), ({"x": 10, "y": 1}, {"x": 10, "y": 2}),
                       ({"y": 5, "x": 7}, {"y": 6, "x": 8})]:
            command({"updateZoneKeyRange": ns, "min": lo, "max": hi, "zone": "west"})
        checks.extend([tags(conn, ns), status(conn, ns)])
    for i, (key, lo, hi, presplit) in enumerate([
            ({"x": 1}, {"x": 0}, {"x": 5}, False),
            ({"x": "hashed"}, {"x": MinKey()}, {"x": MaxKey()}, True),
            ({"x": "hashed"}, {"x": MinKey()}, {"x": Int64(8)}, True),
            ({"x": "hashed"}, {"x": 3}, {"x": 5}, False),
            ({"x": "hashed"}, {"x": Int64(3)}, {"x": Int64(5)}, False),
            ({"x": 1, "y": "hashed"}, {"x": 1, "y": MinKey()}, {"x": 2, "y": MinKey()}, True),
            ({"x": 1, "y": "hashed"}, {"x": 1, "y": Int64(2)}, {"x": 2, "y": Int64(9)}, True),
            ({"x": 1, "y": 1}, {"x": 1}, {"x": 2}, False)]):
        name = f"zonepre{i}"
        ns = "shop." + name
        command({"updateZoneKeyRange": ns, "min": lo, "max": hi, "zone": "east"})
        result = command({"shardCollection": ns, "key": key, "presplitHashedZones": presplit})
        if result["ok"]:
            checks.extend([layout(conn, name), status(conn, ns)])
        else:
            assert conn.config.collections.find_one({"_id": ns}) is None
        checks.append(tags(conn, ns))


def options(conn, command, checks):
    name = "preferences"
    ns = "shop." + name
    for cmd in ("configureCollectionBalancing", "balancerCollectionStatus", "setAllowMigrations"):
        for value, extra in [("absentdb", {"allowMigrations": True}), ("shop", {}),
                             (ns, {}), (ns, {"writeConcern": {"w": 1}}), (1, {"unknown": True})]:
            command({cmd: value, **extra})
    command({"configureCollectionBalancing": ns, "chunkSize": 2, "defragmentCollection": False})
    command({"shardCollection": ns, "key": {"x": 1}})
    for opts in [{}, {"chunkSize": -1}, {"chunkSize": "big"}, {"chunkSize": 1025},
                 {"chunkSize": 0.5}, {"chunkSize": 3.25}, {"chunkSize": 1024}, {"chunkSize": 0},
                 {"enableAutoMerger": 1}, {"enableAutoMerger": False}, {"enableAutoMerger": True},
                 {"defragmentCollection": False}, {"defragmentCollection": True},
                 {"defragmentCollection": False}, {"chunkSize": 17, "enableAutoMerger": False}]:
        reply = command({"configureCollectionBalancing": ns, **opts})
        if reply["ok"]:
            checks.extend((policy(conn, name), layout(conn, name), status(conn, ns)))
    for value in [1, None, False, False, True, False]:
        command({"setAllowMigrations": ns, "allowMigrations": value})
        checks.extend((policy(conn, name), status(conn, ns)))
    for cmd in ["balancerCollectionStatus", "setAllowMigrations", "configureCollectionBalancing"]:
        command({cmd: ns, "allowMigrations": True}, "shop")


def active(conn, command, checks):
    # The balancer remains stopped while fixtures are assembled. Poll for
    # the actual catalog transition so scheduling delays cannot pass a test.
    names = ("boundaries", "compact", "striped", "multicut")
    for name in names:
        ns = "shop." + name
        command({"shardCollection": ns, "key": {"x": 1}})
        rows = [{"_id": x, "x": x} for x in range(10)]
        if name == "striped":
            for row in rows[:2]:
                row["payload"] = "z" * 530_000
        conn.shop[name].insert_many(rows)
        splits = {"multicut": [0, 8], "striped": [1, 2, 3, 4]}.get(name, [0, 4, 8])
        for x in splits:
            command({"split": ns, "middle": {"x": x}})
        if name != "compact":
            command({"updateZoneKeyRange": ns, "zone": "west", "min": {"x": 2},
                     "max": {"x": 4 if name == "striped" else 7}})
        if name in ("compact", "striped"):
            command({"configureCollectionBalancing": ns, "defragmentCollection": True,
                     "enableAutoMerger": False, "chunkSize": 1})
        checks.extend([layout(conn, name), status(conn, ns)])
        assert not checks[-1]["balancerCompliant"]
    assert conn.admin.command("balancerStatus")["mode"] == "off"
    conn.admin.command("balancerStart")
    try:
        poll(lambda: all(status(conn, "shop." + name)["balancerCompliant"] for name in names
                         + ("zonecompound", "zonehash", "preferences")), timeout=75)
    finally:
        conn.admin.command("balancerStop")
    for name, count in zip(names, [6, 1, 3, 5]):
        assert len(catalog(conn, name)[1]) == count
        assert conn.shop[name].count_documents({}) == 10


def run(conn, address):
    checks = []
    command = capture(conn, address, checks)
    membership(conn, command, checks)
    bounds(conn, command, checks)
    options(conn, command, checks)
    active(conn, command, checks)
    return checks


def verify(conn):
    checks = [conn.config.shards.find_one()["tags"]]
    for name in ("zonecompound", "zonehash", "preferences", "boundaries", "compact", "striped", "multicut"):
        ns = "shop." + name
        checks.append((ns, tags(conn, ns), policy(conn, name), status(conn, ns), layout(conn, name)))
    return checks
