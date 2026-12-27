"""Placement requests against the only owner in a config-shard deployment."""
from bson import MaxKey, MinKey

from router_chunks import capture, catalog, layout


def run(conn, address, member):
    checks = []
    command = capture(conn, address, checks)
    ns = "shop.moving"
    command({"shardCollection": ns, "key": {"x": 1}})
    rows = [{"_id": i, "x": i} for i in range(10)]
    conn.shop.moving.insert_many(rows)
    for x in (0, 5, 9):
        command({"split": ns, "middle": {"x": x}})
    previous = catalog(conn, "moving")
    for name, dest, target in [
            ("moveChunk", "to", {"find": {"x": 3}}),
            ("moveRange", "toShard", {"min": {"x": 0}, "max": {"x": 5}}),
            ("moveCollection", "toShard", {})]:
        q = {name: ns, dest: "config", **target}
        command(q, "shop")
        for coll in ["", "shop", "missing_db.c", "shop.none", "config.c", "shop..x", ns]:
            command({**q, name: coll})
        for shard in ["config", "unknown", "", 1, None, member, member.split("/", 1)[1]]:
            command({**q, dest: shard})
        for opts in [{"unknown": True}, {"writeConcern": {"w": 1}}, {"writeConcern": {"w": 2}},
                     {"writeConcern": {"w": "absent"}}, {"readConcern": {"level": "majority"}},
                     {"waitForDelete": 1}, {"_waitForDelete": "yes"}, {"secondaryThrottle": True},
                     {"_secondaryThrottle": 2}, {"forceJumbo": 1}, {"forceJumbo": True}]:
            command({**q, **opts})
        command({name: ns})
        command({name: ns, dest: "config"})
    for peer in ("config", "unknown"):
        base = {"moveChunk": ns, "to": peer}
        for query in [1, {}, {"x": 2}, {"other": 1}, {"x": {"$eq": 5}}, {"x": {"$lt": 3}},
                      {"x": [1]}, {"x": MaxKey()}, {"x": 1, "other": True}]:
            result = command({**base, "find": query})
            if result["ok"]:
                assert type(result["millis"]) is int and result["millis"] >= 0
        for pair in [True, [], [1, 2], [{}, {}], [{"x": 1}], [{"x": 0}, {"x": 5}],
                     [{"x": 0}, {"x": 9}], [{"x": 1}, {"x": 2}], [{"x": MinKey()}, {"x": 0}],
                     [{"x": 1}, {"z": 2}], [{"x": 9}, {"x": MaxKey()}]]:
            command({**base, "bounds": pair})
        command({**base, "find": {"x": 1}, "bounds": [{"x": 0}, {"x": 5}]})
        for opts in [{"min": 1}, {"max": None}, {"max": {}}, {"min": {"x": 4}},
                     {"min": {"x": 4}, "max": {"x": 1}}, {"min": {"x": 1}, "max": {"x": 5}}]:
            command({"moveRange": ns, "toShard": peer, **opts})
    command({"movechunk": ns, "to": "config", "find": {"x": 6}})
    for name in ["removeShard", "removeshard"]:
        for shard in ["config", member, member.split("/", 1)[1], "absent", ""]:
            command({name: shard})
    assert previous == catalog(conn, "moving")
    assert rows == list(conn.shop.moving.find().sort("_id"))
    checks.append(layout(conn, "moving"))
    return checks
