"""Placement transitions, emergency repairs and privilege-independent wire parsing."""
from bson import BSON, Timestamp
from bson.objectid import ObjectId

from router_replacement import fast_placement
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import exchange, frame

DB = "catalog_history"
NS = DB + ".rows"
MOVED = DB + ".retained"
TASKS = "recreateRangeDeletionTasks"
REPAIR = "repairShardedCollectionChunksHistory"
RESET = "resetPlacementHistory"
UNTRACK = "untrackUnshardedCollection"


def envelopes(address):
    checks = []

    def ask(kind, name, encoded):
        exchange_result = exchange(address, encoded)
        assert not exchange_result["closed"] and [r["response_to"] for r in exchange_result["replies"]] == [1, 10], exchange_result
        reply = BSON(bytes.fromhex(exchange_result["replies"][0]["reply"])).decode()
        fields = {k: v for k, v in reply.items() if k in ("ok", "errmsg", "code", "codeName", "help")}
        checks.append((kind, name, BSON.encode(fields)))

    for name, target in [(TASKS, "items"), (REPAIR, NS), (RESET, 1), (UNTRACK, NS)]:
        extra = {"skipEmptyRanges": True} if name == TASKS else {}
        db = DB if name == TASKS else "admin"
        for value in [None, True, 1, [], {}, "", DB, DB + ".", "a.b.c", "a..b", ".b",
                      "bad db.c", "a" * 64 + ".b", "x\0y", "a.x\0y"]:
            for opts in [{}, {"help": True}]:
                ask("type", name, frame(BSON.encode({name: value, **extra, **opts, "$db": db})))
        for options in [{"foo": 1}, {"force": "x"}, {"skipEmptyRanges": 0}, {"skipEmptyRanges": None},
                        {"maxTimeMS": -1}, {"readConcern": {"level": "majority"}},
                        {"writeConcern": {"w": 1}}, {"apiVersion": "1", "apiStrict": True}]:
            ask("option", name, frame(BSON.encode({name: target, **extra, **options, "$db": db})))
        for database in ["admin", "local", DB]:
            ask("database", name, frame(BSON.encode({name: target, **extra, "$db": database})))
        for key, a, b in [(name, target, 1), ("skipEmptyRanges", False, True), ("force", True, False),
                          ("unknown", 1, 1), ("help", False, True), ("$db", db, db)]:
            pairs = [(name, target)] + ([] if key == "skipEmptyRanges" else list(extra.items()))
            if key != name:
                pairs.append((key, a))
            pairs.append((key, b))
            if key != "$db":
                pairs.append(("$db", db))
            ask("duplicate", name, frame(rawdoc(pairs).raw))
        for opts in [{}, {"help": True}, {"unknown": 1}, {"maxTimeMS": -1}]:
            cmd = {name: target, **extra, **opts, "$db": db}
            ask("sequence", name, frame(BSON.encode(cmd), sequence=("payload", [{}])))
    return checks


def chunks(config, row):
    return list(config.chunks.find({"uuid": row["uuid"]}).sort("min"))


def placements(config, ns):
    rows = list(config.placementHistory.find({"nss": ns}).sort("timestamp"))
    times = [r["timestamp"] for r in rows]
    assert all(isinstance(r["_id"], ObjectId) for r in rows)
    assert times == sorted(set(times)) and all(isinstance(t, Timestamp) for t in times)
    return rows


def verify(conn):
    cfg = conn.config
    current = cfg.collections.find_one({"_id": MOVED})
    log = placements(cfg, MOVED)
    assert len(log) == 1 and log[0]["shards"] == ["config"] and log[0]["uuid"] == current["uuid"]
    marks = placements(cfg, "")
    assert len(marks) == 2 and marks[0]["timestamp"] == Timestamp(0, 1)
    assert marks[0]["shards"] == ["config"] and marks[1]["shards"] == []
    parts = chunks(cfg, current)
    assert all(c["historyIsAt40"] and c["history"] == [{"validAfter": c["onCurrentShardSince"],
                                                        "shard": "config"}] for c in parts)
    assert log[0]["timestamp"] == max(c["onCurrentShardSince"] for c in parts)
    assert len(parts) == 2 and parts[0]["max"] == parts[1]["min"] == {"_id": 4}
    assert conn[DB].retained.find_one() == {"_id": 9}
    assert not cfg.rangeDeletions.count_documents({"collectionUuid": current["uuid"]})
    return [("post-reset", MOVED, [c["lastmod"] for c in parts], [r["shards"] for r in marks])]


def run(conn, member, address):
    checks = envelopes(address)
    admin, local, db, cfg = conn.admin, member.admin, conn[DB], conn.config

    def check(database, cmd, code=None):
        result = database.command(cmd, check=False)
        assert result.get("code") == code, (cmd, result)
        checks.append(("history", next(iter(cmd)), result.get("code"), result.get("errmsg")))

    def parts():
        return chunks(cfg, cfg.collections.find_one({"_id": NS}))

    db.rows.insert_one({"_id": 9})
    db.command({"create": "v", "viewOn": "rows", "pipeline": []})
    first, = placements(cfg, DB)
    assert first["timestamp"] == cfg.databases.find_one({"_id": DB})["version"]["timestamp"]
    assert "uuid" not in first and first["shards"] == ["config"]
    for flag in [False, True]:
        for collection, code in [("rows", None), ("absent", 26), ("v", 166), (1, 26), (2, 2)]:
            check(db, {TASKS: collection, "skipEmptyRanges": flag}, code)
    check(admin, {UNTRACK: NS})
    check(admin, {UNTRACK: DB + ".absent"})
    check(admin, {REPAIR: NS}, 117)
    admin.command({"shardCollection": NS, "key": {"_id": 1}})
    old = cfg.collections.find_one({"_id": NS})
    placement, = placements(cfg, NS)
    assert placement["uuid"] == old["uuid"] and placement["timestamp"] == old["timestamp"]
    check(admin, {UNTRACK: NS}, 73)
    for middle in [1, 2, 0]:
        admin.command({"split": NS, "middle": {"_id": middle}})
    before = parts()
    assert len(before) == 4
    check(admin, {REPAIR: NS})
    fixed = parts()
    assert [c["_id"] for c in fixed] == [c["_id"] for c in before]
    for i, chunk in enumerate(fixed):
        assert chunk["lastmod"] == Timestamp(2, i) and chunk["historyIsAt40"] is True
        assert chunk["onCurrentShardSince"] > old["timestamp"]
        assert chunk["history"] == [{"validAfter": fixed[0]["onCurrentShardSince"], "shard": "config"}]
    for flag in [False, None, "yes", 1, {}, []]:
        check(admin, {REPAIR: NS, "force": flag})
        assert parts() == fixed
    check(admin, {REPAIR: NS, "force": True})
    forced = parts()
    assert [c["lastmod"] for c in forced] == [Timestamp(3, i) for i in range(4)]
    assert forced[0]["onCurrentShardSince"] > fixed[0]["onCurrentShardSince"]
    assert placements(cfg, NS) == [placement]
    admin.command({"split": NS, "middle": {"_id": 7}})
    assert [c.get("historyIsAt40") for c in parts()] == [True] * 3 + [None] * 2
    check(admin, {REPAIR: NS})
    updated = parts()
    assert updated[:3] == forced[:3]
    assert [c["lastmod"] for c in updated[3:]] == [Timestamp(4, 0), Timestamp(4, 1)]
    check(db, {TASKS: "rows", "skipEmptyRanges": False})
    assert not cfg.rangeDeletions.count_documents({"collectionUuid": old["uuid"]})
    check(admin, {RESET: 1, "writeConcern": {"w": "majority"}})
    current, = placements(cfg, NS)
    assert current["timestamp"] == updated[-1]["onCurrentShardSince"] and current["uuid"] == old["uuid"]
    assert placements(cfg, DB)[0]["timestamp"] == first["timestamp"]

    with fast_placement(member):
        admin.command({"unshardCollection": NS, "toShard": "config"})
    tracked = cfg.collections.find_one({"_id": NS})
    assert tracked["unsplittable"] and tracked["uuid"] != old["uuid"]
    assert [event["uuid"] for event in placements(cfg, NS)] == [old["uuid"], tracked["uuid"]]
    admin.command({"addShardToZone": "config", "zone": "historyZone"})
    zone = {"updateZoneKeyRange": NS, "min": {"_id": 0}, "max": {"_id": 10}}
    admin.command({**zone, "zone": "historyZone"})
    check(admin, {UNTRACK: NS})
    events = placements(cfg, NS)
    assert len(events) == 3 and events[-1]["uuid"] == tracked["uuid"] and events[-1]["shards"] == []
    assert not cfg.collections.find_one({"_id": NS}) and not chunks(cfg, tracked)
    assert cfg.tags.count_documents({"ns": NS}) == 1
    assert local.command({"getShardVersion": NS})["global"] == "UNKNOWN"
    assert member[DB].rows.find_one() == {"_id": 9}
    assert local.command({"getShardVersion": NS})["global"] == "UNKNOWN"
    check(admin, {UNTRACK: NS})
    assert events == placements(cfg, NS)
    assert db.rows.find_one() == {"_id": 9}
    assert local.command({"getShardVersion": NS})["global"] == Timestamp(0, 0)
    admin.command({**zone, "zone": None})
    admin.command({"removeShardFromZone": "config", "zone": "historyZone"})

    admin.command({"shardCollection": NS, "key": {"_id": 1}})
    admin.command({"renameCollection": NS, "to": MOVED})
    source = placements(cfg, NS)[-1]
    target, = placements(cfg, MOVED)
    assert source["shards"] == [] and source["timestamp"] < target["timestamp"]
    assert source["uuid"] == target["uuid"] == tracked["uuid"]
    admin.command({"split": MOVED, "middle": {"_id": 4}})
    check(admin, {REPAIR: MOVED})
    for suffix in ["zoo", "alpha", "beta"]:
        admin.command({"shardCollection": "ph_drop." + suffix, "key": {"_id": 1}})
    conn.drop_database("ph_drop")
    dropped = list(cfg.placementHistory.find({"nss": {"$regex": "^ph_drop"}, "shards": []}).sort("timestamp"))
    assert [r["nss"] for r in dropped] == ["ph_drop.alpha", "ph_drop.beta", "ph_drop.zoo", "ph_drop"], dropped
    for _ in range(2):
        check(admin, {RESET: 1})
        assert not placements(cfg, NS) and not placements(cfg, "ph_drop")
        checks.extend(verify(conn))
    return checks
