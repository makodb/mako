"""Validate catalog audit scopes, reply field order and real driver continuations."""
from bson import Binary, Int64

from retry_writes import send
from router_chunks import capture


def scopes(conn, command, checks):
    for db, targets in [
        ("admin", [1, "a", "$cmd.aggregate"]),
        ("config", [1, "collections"]),
        ("shop", [1, "untracked", "rs_indexes", "absent", "system.views", "$cmd.aggregate"]),
        ("missing_db", [1, "absent"]),
        ("local", [1, "", 0]),
    ]:
        for target in targets:
            for flag in (False, True):
                reply = command({"checkMetadataConsistency": target, "checkIndexes": flag}, db)
                if reply.get("ok"):
                    cursor = reply["cursor"]
                    assert isinstance(cursor["id"], Int64)
                    assert not cursor["id"] and not cursor["firstBatch"], cursor
                    checks.append((list(cursor), cursor["ns"]))

    for target in [None, 0, 2, True, False, 1.2, [], {}, Binary(b"a" * 16, 4),
                   ".bad", "", "bad\0name", "a$b", "a.b"]:
        command({"checkMetadataConsistency": target}, "shop")
    for option in [
        {"checkIndexes": 0}, {"checkIndexes": 1.5}, {"checkIndexes": "true"}, {"checkIndexes": []},
        {"help": True}, {"cursor": {"x": 1}}, {"cursor": None}, {"cursor": 1},
        {"cursor": {"batchSize": -1.5}}, {"cursor": {"batchSize": True}},
        {"maxTimeMS": False}, {"readConcern": {"level": "majority"}},
        {"writeConcern": {"w": 1}}, {"unknown": 1}, {"apiVersion": "1", "apiStrict": True},
    ]:
        command({"checkMetadataConsistency": 1, **option}, "shop")

    # A driver-created session owns its metadata cursor until exhaustion.
    with conn.start_session() as session:
        for db, target in [("admin", 1), ("shop", 1), ("shop", "rs_indexes")]:
            first = conn[db].command({"checkMetadataConsistency": target, "cursor": {"batchSize": 0}},
                                     session=session)["cursor"]
            assert first["id"] and not first["firstBatch"], first
            name = first["ns"].split(".", 1)[1]
            more = conn[db].command({"getMore": first["id"], "collection": name}, session=session)["cursor"]
            assert more == {"id": 0, "ns": first["ns"], "nextBatch": []}, more
            checks.append((list(first), list(more), more))


def listing(conn, address, checks):
    # listCollections is unsorted. Compare every entry, and verify BSON
    # header order separately on each page without depending on UUIDs.
    names = ["mc_hashed", "mc_peer"]
    conn.shop.create_collection(names[1])
    try:
        first = send(address, {"listCollections": 1, "filter": {"name": {"$in": names}},
                               "cursor": {"batchSize": 0}, "$db": "shop"})["cursor"]
        assert list(first) == ["id", "ns", "firstBatch"] and first["firstBatch"] == []
        rows = []
        cursor = first
        while cursor["id"]:
            cursor = send(address, {"getMore": cursor["id"], "collection": "$cmd.listCollections",
                                    "batchSize": 1, "$db": "shop"})["cursor"]
            assert list(cursor) == ["id", "ns", "nextBatch"] and cursor["ns"] == first["ns"]
            assert len(cursor["nextBatch"]) <= 1
            rows.extend((r["name"], r["type"]) for r in cursor["nextBatch"])
        assert sorted(rows) == [(n, "collection") for n in names], rows
        checks.append(sorted(rows))
    finally:
        conn.shop[names[1]].drop()


def run(conn, direct, address):
    checks = []
    command = capture(conn, address, checks)
    coll = "mc_hashed"
    ns = "shop." + coll
    conn.admin.command({"shardCollection": ns, "key": {"x": "hashed"}})
    conn.shop[coll].insert_one({"_id": 10, "x": 2})
    conn.shop[coll].drop_index("x_hashed")
    for flag in [False, True]:
        reply = command({"checkMetadataConsistency": coll, "checkIndexes": flag}, "shop")
        assert reply["cursor"]["firstBatch"] == [], reply
    scopes(conn, command, checks)
    listing(conn, address, checks)
    for query in [
        {"find": coll, "batchSize": 0},
        {"aggregate": coll, "pipeline": [], "cursor": {"batchSize": 0}},
        {"listIndexes": coll, "cursor": {"batchSize": 0}},
        {"checkMetadataConsistency": coll, "cursor": {"batchSize": 0}},
    ]:
        first = send(address, {**query, "$db": "shop"})["cursor"]
        assert first["id"] and first["firstBatch"] == [], first
        more = send(address, {"getMore": first["id"], "collection": coll, "$db": "shop"})["cursor"]
        assert more["id"] == 0 and more["ns"] == ns
        checks.append((list(first), list(more), more["nextBatch"]))
    first = send(address, {"checkMetadataConsistency": coll, "cursor": {"batchSize": 0}, "$db": "shop"})["cursor"]
    reply = send(address, {"killCursors": coll, "cursors": [first["id"]], "$db": "shop"})
    assert reply["cursorsKilled"] == [first["id"]]
    gone = send(address, {"getMore": first["id"], "collection": coll, "$db": "shop"})
    assert gone["code"] == 43, gone
    checks.append(gone["codeName"])
    conn.shop[coll].drop()
    return checks
