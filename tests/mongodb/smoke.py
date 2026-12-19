#!/usr/bin/env python3
"""Small real-driver and durable-reopen checkpoint; no reference server needed."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from bson import Binary, Decimal128, Int64
from pymongo import MongoClient
from pymongo.errors import DuplicateKeyError
from pymongo.server_api import ServerApi

from integration import client, mako_server


def main():
    if not Path("/.dockerenv").exists() and not Path("/run/.containerenv").exists():
        raise RuntimeError("driver smoke tests require a container")
    target = Path(os.environ["CARGO_TARGET_DIR"])
    paths = json.loads((target / "mongo-tools/paths.json").read_text())
    binary = target / "debug/mako-mongodb"
    results = target / "mongodb-smoke"
    results.mkdir(exist_ok=True)
    record = results / "result.json"
    record.unlink(missing_ok=True)

    value = {"wide": Int64(9007199254740993), "decimal": Decimal128("1.25"),
             "binary": Binary(b"\x00\xff", 128)}
    with tempfile.TemporaryDirectory(prefix="mongodb-smoke-") as temporary:
        data = Path(temporary) / "mako"
        with (results / "server.log").open("w") as log, mako_server(binary, data, log) as (address, digest):
            for stable in (False, True):
                options = {"server_api": ServerApi("1", strict=True)} if stable else {}
                with client(address, **options) as connection:
                    collection = connection.storage_smoke[f"python_{stable}"]
                    collection.create_index("k", unique=True)
                    collection.insert_many([{"_id": 1, "k": "a", "n": 2, **value},
                                            {"_id": 2, "k": "b", "n": 3}])
                    assert collection.find_one({"_id": 1}) == {"_id": 1, "k": "a", "n": 2, **value}
                    assert [row["_id"] for row in collection.find().sort("_id").batch_size(1)] == [1, 2]
                    try:
                        collection.insert_one({"_id": 3, "k": "a"})
                    except DuplicateKeyError as error:
                        assert error.code == 11000
                    else:
                        raise AssertionError("unique index accepted duplicate")
                    assert collection.update_one({"_id": 1}, {"$inc": {"n": 1}}).modified_count == 1
                    assert list(collection.aggregate([{"$group": {"_id": None, "total": {"$sum": "$n"}}}])) == [{"_id": None, "total": 6}]
                    combined = collection.aggregate([
                        {"$unionWith": {"pipeline": [{"$documents": [{"n": 4}, {"n": 4}]}]}},
                        {"$project": {"_id": 0, "n": 1}},
                    ], batchSize=1)
                    assert sorted(row["n"] for row in combined) == [3, 3, 4, 4]
                    assert list(collection.aggregate([{"$bucketAuto": {"groupBy": "$n", "buckets": 3}}])) == [
                        {"_id": {"min": 3, "max": 3}, "count": 2},
                    ]
            with client(address) as connection:
                books = connection.storage_smoke.books
                books.create_index([("tag", 1), ("title", "text")], name="titles", weights={"title": 2})
                books.insert_many([{"_id": 1, "tag": 1, "title": "Blue lakes"},
                                   {"_id": 2, "tag": 2, "title": "blue"},
                                   {"_id": 3, "tag": 1, "title": "red"}])
                books.update_one({"_id": 3}, {"$set": {"title": "blue blue"}})
                events = connection.storage_smoke.create_collection("events", capped=True, size=1024, max=2)
                events.insert_many([{"_id": n} for n in [3, 8, 1]])
                for name in ["scratch", "converted"]:
                    events.database.command({"cloneCollectionAsCapped": "events",
                                             "toCollection": name, "size": 512, "temp": True})
                    assert events.database[name].options()["temp"]
                events.database.command({"convertToCapped": "converted", "size": 1024})
                events.database.command({"createRole": "observer", "roles": ["read"], "privileges": []})
                events.database.command({"createUser": "storage-reader", "roles": ["observer"],
                                         "pwd": "smoke-example-only"})
                account, = events.database.command({"usersInfo": "storage-reader"})["users"]
                user_id = account["userId"]
                events.database.command({"profile": 1, "filter": {"command.comment": "restart"}})
                assert events.find_one({"_id": 1}, comment="restart")["_id"] == 1
                connection.admin.command({"setClusterParameter": {"defaultMaxTimeMS": {
                    "readOperations": Decimal128("2800.5")}}})
            node_script = Path(paths["node_project"]) / "storage-smoke.mjs"
            shutil.copyfile(Path(__file__).with_suffix(".mjs"), node_script)
            node = subprocess.run([paths["node"], str(node_script), address], check=True,
                                  stdout=subprocess.PIPE, text=True)
            node_result = json.loads(node.stdout)
            assert node_result == {"node_scenarios": 2}
        with (results / "restart.log").open("w") as log, mako_server(binary, data, log) as (address, reopened):
            assert reopened == digest, "server build changed between runs"
            with client(address) as connection:
                stored = connection.config.clusterParameters.find_one({"_id": "defaultMaxTimeMS"})
                assert stored["readOperations"] == Decimal128("2800.5")
                read = connection.admin.command({"getClusterParameter": "defaultMaxTimeMS"})
                normalized = read["clusterParameters"][0]["readOperations"]
                assert isinstance(normalized, Int64) and normalized == 2800
                events = connection.storage_smoke.events
                observer, = events.database.command({"rolesInfo": "observer"})["roles"]
                assert observer["inheritedRoles"] == [{"role": "read", "db": "storage_smoke"}]
                account, = events.database.command({"usersInfo": "storage-reader", "showPrivileges": True})["users"]
                assert account["userId"] == user_id
                for method in ["SCRAM-SHA-1", "SCRAM-SHA-256"]:
                    with MongoClient(address, username="storage-reader", password="smoke-example-only",
                                     authSource=events.database.name, authMechanism=method,
                                     retryWrites=False, directConnection=True) as login:
                        info = login.admin.command("connectionStatus")["authInfo"]
                        assert info["authenticatedUsers"] == [{"user": "storage-reader", "db": events.database.name}]
                        assert {r["role"] for r in info["authenticatedUserRoles"]} == {"read", "observer"}
                assert {item["role"] for item in account["inheritedRoles"]} == {"read", "observer"}
                assert "credentials" not in account
                assert events.database.command({"profile": -1}) == {
                    "was": 0, "slowms": 100, "sampleRate": 1.0, "ok": 1.0}
                history = events.database["system.profile"]
                assert history.options() == {"capped": True, "size": 1048576}
                assert list(history.find({}, {"op": 1, "command.comment": 1})) == [
                    {"op": "query", "command": {"comment": "restart"}}]
                assert events.database.command({"validate": "system.profile", "full": True})["valid"]
                assert events.options() == {"capped": True, "size": 1024, "max": 2}
                assert "scratch" not in events.database.list_collection_names()
                converted = events.database.converted
                assert converted.options() == events.options()
                assert [row["_id"] for row in converted.find()] == [8, 1]
                assert [row["_id"] for row in events.find()] == [8, 1]
                events.insert_one({"_id": 0})
                assert [row["_id"] for row in events.find()] == [1, 0]
                for stable in (False, True):
                    collection = connection.storage_smoke[f"python_{stable}"]
                    assert collection.count_documents({}) == 2
                    assert collection.find_one({"_id": 1}) == {"_id": 1, "k": "a", "n": 3, **value}
                assert connection.storage_smoke.node_plain.count_documents({}) == 2
                assert connection.storage_smoke.node_stable.count_documents({}) == 2
                books = connection.storage_smoke.books
                query = {"tag": 1, "$text": {"$search": "blue"}}
                score = {"$meta": "textScore"}
                assert list(books.find(query, {"_id": 1, "rank": score}).sort([("rank", score)])) == [
                    {"_id": 3, "rank": 3.0}, {"_id": 1, "rank": 1.5},
                ]
                assert books.find_one({"tag": 1, "$text": {"$search": "red"}}) is None
                assert books.delete_many(query).deleted_count == 2
                assert books.count_documents({"tag": 2, "$text": {"$search": "blue"}}) == 1
                for name in ("out_plain", "out_stable"):
                    collection = connection.storage_smoke[name]
                    assert list(collection.find().sort("_id")) == [{"_id": 1, "k": "a"}, {"_id": 2, "k": "b"}]
                    assert collection.index_information()["k_1"]["unique"]
                for name in ("merge_plain", "merge_stable"):
                    collection = connection.storage_smoke[name]
                    assert list(collection.find().sort("_id")) == [
                        {"_id": 1, "old": True, "k": "a"}, {"_id": 2, "k": "b"}, {"_id": 10, "k": "untouched"},
                    ]
    result = {"python_scenarios": 2, **node_result, "durable_restart": True,
              "binary_sha256": digest}
    record.write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result), flush=True)


if __name__ == "__main__":
    main()
