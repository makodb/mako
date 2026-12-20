#!/usr/bin/env python3
"""Compare the embedded config shard to a disposable MongoDB 8.0.38 mongos."""
from contextlib import ExitStack, contextmanager
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import secrets

from bson import Binary, ObjectId, Timestamp
from pymongo import MongoClient

import router_chunks
import router_vectors
import router_versions
import router_zones
import router_moves
import router_security
import router_replacement
import router_reshard
import router_consistency
import router_history
import router_registration
import router_options
import command_discovery
import router_collections
from integration import client, process, wait_ready
from replica_group import addresses, poll
from retry_writes import send

SET = "mako-cfg"


@contextmanager
def deployment(paths, root, binary, log, endpoints, fresh, digests, secure=False):
    member, address = endpoints
    root.mkdir(exist_ok=True)
    with ExitStack() as stack:
        def start(executable, args, bind):
            child = stack.enter_context(process([str(executable), *args], stdout=log, stderr=log))
            wait_ready(bind, child)
            return child

        def flags(bind):
            return ["--bind_ip", "127.0.0.1", "--port", bind.split(":")[1], "--nounixsocket"]

        common = ["--dbpath", str(root), "--replSet", SET, "--oplogSize", "64"]
        internal = []
        if secure:
            if binary:
                common += ["--auth"]
            else:
                key = root / "cluster.key"
                if fresh:
                    with os.fdopen(os.open(key, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "w") as out:
                        out.write(secrets.token_hex(54))
                internal = ["--keyFile", str(key)]
                common += internal
        if binary:
            node = start(binary, [*common, "--bind", member, "--makoRouter", address], member)
            with open(f"/proc/{node.pid}/exe", "rb") as f:
                digests.add(hashlib.file_digest(f, "sha256").hexdigest())
        else:
            start(paths["mongod"], [*flags(member), *common, "--configsvr",
                                   "--wiredTigerCacheSizeGB", "0.25"], member)
        direct = stack.enter_context(client(member))
        if fresh:
            direct.admin.command({"replSetInitiate": {
                "_id": SET, "configsvr": True, "members": [{"_id": 0, "host": member}]}})
        poll(lambda: direct.admin.command("hello").get("isWritablePrimary"))
        assert direct.admin.command("hello")["configsvr"] == 2
        if not secure:
            assert direct.admin.command("replSetGetConfig")["config"]["configsvr"]
        if not binary:
            start(Path(paths["mongod"]).with_name("mongos"),
                  [*flags(address), *internal, "--configdb", f"{SET}/{member}"], address)
        conn = stack.enter_context(MongoClient(f"mongodb://{address}/",
                                   serverSelectionTimeoutMS=20000, socketTimeoutMS=30000))
        conn.admin.command("ping")
        assert conn.topology_description.topology_type_name == "Sharded"
        if not binary and not secure:
            assert direct.server_info()["version"] == conn.server_info()["version"] == "8.0.38"
        yield direct, conn


def command(address, request, db="admin"):
    return send(address, {**request, "$db": db})


def outcome(reply):
    if reply.get("ok") == 1:
        assert not any(k in reply for k in ["writeConcernError", "writeErrors"]), reply
        return True
    return reply.get("code"), reply.get("codeName"), reply.get("errmsg")


def clean(reply):
    exclude = {"operationTime", "$clusterTime", "topologyVersion", "connectionId", "localTime"}
    return {k: v for k, v in reply.items() if k not in exclude}


def envelopes(address):
    checks = []
    for name in ("isdbgrid", "listShards", "getShardMap", "transitionFromDedicatedConfigServer",
                 "enableSharding", "flushRouterConfig", "balancerStatus", "balancerStop", "balancerStart"):
        value = "shop" if name == "enableSharding" else 1
        for fields, database in [
                ({}, "shop"), ({"unknown": 1}, "admin"),
                ({"apiVersion": "1", "apiStrict": True}, "admin"),
                ({"writeConcern": {"w": 1}}, "admin"),
                ({"readConcern": {"level": "majority"}}, "admin")]:
            q = {name: value, **fields}
            checks.append((q, database, outcome(command(address, q, database))))
        checks.append(clean(command(address, {name: value, "help": True})))
    for field, values in [
        ("enableSharding", ["", "a.", "a b", "a$", "x" * 64, "admin", "config", "local", 1, {}, True]),
        ("flushRouterConfig", [False, 0, {}, None, "", "shop", "shop.products"]),
        ("getDatabaseVersion", ["shop.c", "other", "local", 123]),
        ("getShardVersion", ["shop.c", "other.c", 123]),
        ("movePrimary", ["shop", "other", "admin", "config", "shop.c"]),
        ("changePrimary", ["shop", "other", "admin", "config", "shop.c"]),
    ]:
        for name in values:
            q = {field: name}
            if field in ("movePrimary", "changePrimary"):
                q["to"] = "config"
            checks.append((q, outcome(command(address, q))))
    for name in ["unknown", "config", 123, None, ""]:
        q = {"enableSharding": "shop", "primaryShard": name}
        checks.append((q, outcome(command(address, q))))
    return checks


def discovery(endpoints, direct, conn):
    member, address = endpoints
    checks = []
    for name in ("hello", "isMaster", "ismaster"):
        response = command(address, {name: 1})
        assert response["msg"] == "isdbgrid" and "setName" not in response
        assert isinstance(response["topologyVersion"]["processId"], ObjectId)
        checks.append(clean(response))
    grid = command(address, {"isdbgrid": 1})
    assert grid["isdbgrid"] == 1 and grid["hostname"]
    checks.append(sorted(clean(grid)))
    for name in ("shardingState", "replSetStepDown", "replSetGetConfig", "dbHash", "replSetGetStatus"):
        checks.append(clean(command(address, {name: 1})))
    checks.append(clean(command(address, {"find": "x"}, "local")))
    checks.append(clean(command(member, {"listShards": 1})))
    cfg = direct.admin.command("shardingState")
    assert cfg["enabled"] and cfg["configServer"] == f"{SET}/{member}"
    assert cfg["clusterId"] == conn.config.version.find_one({"_id": 1})["clusterId"]
    assert cfg["shardName"] == "config"
    mapping = clean(command(address, {"getShardMap": 1}))
    assert mapping == {"map": {"config": f"{SET}/{member}"}, "hosts": {member: "config"},
                       "connStrings": {f"{SET}/{member}": "config"}, "ok": 1.0}
    commands = conn.admin.command("listCommands")["commands"]
    assert "replSetReconfig" not in commands
    for name in ("hello", "isMaster", "listShards", "isdbgrid", "enableSharding", "getDatabaseVersion",
                 "getShardVersion", "transitionFromDedicatedConfigServer", "transitionToDedicatedConfigServer",
                 "getShardMap", "flushRouterConfig", "movePrimary", "changePrimary", "balancerStatus",
                 "balancerStart", "balancerStop", "shardCollection", "split", "mergeChunks",
                 "mergeAllChunksOnShard", "clearJumboFlag", "refineCollectionShardKey",
                 "addShardToZone", "removeShardFromZone", "updateZoneKeyRange", "configureCollectionBalancing",
                 "setAllowMigrations", "balancerCollectionStatus", "moveRange", "moveChunk",
                 "moveCollection", "removeShard", "unshardCollection", "abortUnshardCollection",
                 "abortMoveCollection", "abortReshardCollection", "cleanupReshardCollection",
                 "commitReshardCollection", "reshardCollection", "netstat", "addShard",
                 "checkMetadataConsistency", "aggregate", "listDatabases", "commitTransaction", "find"):
        checks.append((name, commands[name]))
    return checks


def cursor_ownership(endpoints):
    member, address = endpoints
    checks = []
    for owner, other in [(member, address), (address, member)]:
        cursor = command(owner, {"find": "items", "sort": {"_id": 1}, "batchSize": 2}, "shop")["cursor"]
        ident = cursor["id"]
        assert ident and len(cursor["firstBatch"]) == 2
        more = {"getMore": ident, "collection": "items", "batchSize": 3}
        checks.append(command(other, more, "shop")["code"])
        kill = {"killCursors": "items", "cursors": [ident]}
        assert command(other, kill, "shop")["cursorsNotFound"] == [ident]
        checks.append(command(owner, more, "shop")["cursor"]["nextBatch"])
        assert command(owner, kill, "shop")["cursorsKilled"] == [ident]
    return checks


def run(paths, root, binary, log, script, digests):
    endpoints = addresses(2)
    member, address = endpoints
    checks = []
    for fresh in [True, False]:
        with deployment(paths, root, binary, log, endpoints, fresh, digests) as (direct, conn):
            checks += discovery(endpoints, direct, conn)
            admin = conn.admin
            config = conn.config
            if fresh:
                checks += command_discovery.compare(direct, "direct", binary is None)
                checks += command_discovery.compare(conn, "router", binary is None)
                assert admin.command("listShards")["shards"] == []
                checks += router_registration.dedicated(conn, direct, address)
                for q, db in [({"find": "x"}, "shop"), ({"create": "x"}, "shop"),
                              ({"insert": "x", "documents": [{"n": 1}]}, "shop"),
                              ({"enableSharding": "shop"}, "admin"),
                              ({"transitionToDedicatedConfigServer": 1}, "admin")]:
                    checks.append(clean(command(address, q, db)))
                admin.command("transitionFromDedicatedConfigServer")
                poll(lambda: admin.command("listShards")["shards"])
                checks += envelopes(address)
                checks += router_registration.run(conn, direct, address)
                checks += router_options.run(conn, direct, address)
                cluster = config.version.find_one()
                assert isinstance(cluster["clusterId"], ObjectId)
                shard, = admin.command("listShards")["shards"]
                assert shard["_id"] == "config" and shard["state"] == 1
                assert shard["host"] == f"{SET}/{member}" and isinstance(shard["topologyTime"], Timestamp)
                assert shard == config.shards.find_one()
                assert shard["replSetConfigVersion"] in (-1, 1)
                checks.append(sorted(shard))
                admin.command({"enablesharding": "shop"})
                assert command(address, {"listshards": 1})["shards"] == [shard]
                placement = config.databases.find_one({"_id": "shop"})
                assert placement["primary"] == "config" and placement["version"]["lastMod"] == 1
                version = placement["version"]
                assert isinstance(version["uuid"], Binary) and version["uuid"].subtype == 4
                assert isinstance(version["timestamp"], Timestamp)
                assert admin.command({"getDatabaseVersion": "shop"})["dbVersion"] == version
                assert admin.command({"getShardVersion": "shop"})["version"] == version
                for host in (member, f"{SET}/{member}"):
                    checks.append(outcome(command(address, {"enableSharding": "shop", "primaryShard": host})))
                checks.append(clean(command(address, {"enableSharding": "SHOP"})))
                checks.append(clean(command(address, {"transitionToDedicatedConfigServer": 1})))
                conn.auto.inventory.insert_one({"_id": 9})
                implicit = config.databases.find_one({"_id": "auto"})
                assert implicit["primary"] == "config"
                conn.drop_database("auto")
                assert config.databases.find_one({"_id": "auto"}) is None
                conn.auto.inventory.insert_one({"_id": 10})
                assert config.databases.find_one({"_id": "auto"})["version"] != implicit["version"]
                conn.shop.items.insert_many([{"_id": i, "price": i} for i in range(9)])
                with conn.start_session() as session:
                    with session.start_transaction():
                        conn.shop.items.update_one({"_id": 1}, {"$inc": {"price": 1}}, session=session)
                        assert conn.shop.items.find_one({"_id": 1}, session=session)["price"] == 2
                checks += router_collections.run(conn, f"{SET}/{member}", address)
                admin.command("balancerStop")
                checks += router_chunks.run(conn, direct, address)
                checks += router_vectors.run(conn, direct)
                checks += router_versions.run(conn, direct, f"{SET}/{member}")
                checks += router_zones.run(conn, address)
                checks += router_moves.run(conn, address, f"{SET}/{member}")
                checks += router_replacement.run(conn, direct, address)
                checks += router_reshard.run(conn, direct, address)
                checks += router_consistency.run(conn, direct, address)
                checks += router_history.run(conn, direct, address)
                shard, = admin.command("listShards")["shards"]
                assert shard == config.shards.find_one()
            else:
                assert config.version.find_one() == cluster
                assert config.databases.find_one({"_id": "shop"}) == placement
                checks += router_registration.retry(conn, direct, address)
                restarted, = admin.command("listShards")["shards"]
                assert restarted == {**shard, "replSetConfigVersion": 1}, (shard, restarted)
                assert conn.auto.inventory.find_one() == {"_id": 10}
            checks += router_collections.verify(conn)
            checks += router_chunks.verify(conn)
            checks += router_zones.verify(conn)
            checks += router_replacement.verify(conn)
            checks += router_reshard.verify(conn)
            checks += router_history.verify(conn)
            for name in ["shards", "databases", "tags", "chunks", "collections", "version", "placementHistory", "rangeDeletions"]:
                checks.append((name, list(config[name].list_indexes())))
            checks.append(list(conn.shop.items.find().sort("_id").batch_size(2)))
            checks += cursor_ownership(endpoints)
            checks.append(sorted(conn.list_database_names()))
            sizes = admin.command("listDatabases")
            assert all(row["shards"] == {"config": row["sizeOnDisk"]} for row in sizes["databases"])
            checks.append([(d["name"], d["empty"]) for d in sizes["databases"]])
            for mode in (["off"] if fresh else ["off", "full"]):
                if mode == "full":
                    admin.command("balancerStart")
                status = admin.command("balancerStatus")
                assert status["mode"] == mode and status["numBalancerRounds"] >= 0 and status["term"] > 0
                checks.append(config.settings.find_one({"_id": "balancer"}))
            result = subprocess.run([paths["node"], str(script), address, "first" if fresh else "again"],
                                    capture_output=True, timeout=60, text=True)
            assert result.returncode == 0, result.stderr
            checks.append(json.loads(result.stdout))
    return checks


def main():
    if not any(Path(p).exists() for p in ("/.dockerenv", "/run/.containerenv")):
        raise RuntimeError("router tests require a container")
    target = Path(os.environ["CARGO_TARGET_DIR"])
    paths = json.loads((target / "mongo-tools/paths.json").read_text())
    results = target / "mongodb-router"
    results.mkdir(exist_ok=True)
    record = results / "result.json"
    record.unlink(missing_ok=True)
    with tempfile.TemporaryDirectory(prefix="mongo-config-") as folder:
        root = Path(folder)
        (root / "node_modules").symlink_to(Path(paths["node_project"]) / "node_modules")
        script = root / "router.mjs"
        script.write_bytes(Path(__file__).with_suffix(".mjs").read_bytes())
        digests = set()
        outcomes = []
        auth_counts = set()
        for name, binary in [("reference", None), ("mako", target / "debug/mako-mongodb")]:
            with (results / (name + ".log")).open("w") as log:
                outcomes.append(run(paths, root / name, binary, log, script, digests))
            endpoints = addresses(2)
            with (results / (name + "-auth.log")).open("w") as log:
                with deployment(paths, root / (name + "-auth"), binary, log, endpoints,
                                True, digests, secure=True) as (_, conn):
                    auth = router_security.run(conn, endpoints[1], endpoints[0])
                    auth_counts.add(len(auth))
                    outcomes[-1].extend(auth)
        expected, actual = outcomes
        assert len(expected) == len(actual)
        for i, (e, a) in enumerate(zip(expected, actual)):
            assert a == e, (i, e, a)
        digest, = digests
        count, = auth_counts
        summary = {"router_comparisons": len(expected), "binary_sha256": digest,
                   "auth_comparisons": count, "node_cycles": 2, "config_shard": True, "durable_restart": True}
        record.write_text(json.dumps(summary) + "\n")
        print(json.dumps(summary))


if __name__ == "__main__":
    main()
