#!/usr/bin/env python3
"""Small real-driver and durable-reopen checkpoint; no reference server needed."""
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import selectors
import shutil
import subprocess
import tempfile

from bson import Binary, Decimal128, Int64
from pymongo.errors import DuplicateKeyError
from pymongo.server_api import ServerApi

from integration import client, process, wait_ready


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

    @contextmanager
    def server(data, log):
        with process([str(binary), "--dbpath", str(data), "--bind", "127.0.0.1:0"],
                     stdout=subprocess.PIPE, stderr=log, text=True) as child:
            with selectors.DefaultSelector() as selector:
                selector.register(child.stdout, selectors.EVENT_READ)
                if not selector.select(timeout=30):
                    raise RuntimeError("Mako did not report its listen address")
            line = child.stdout.readline().strip()
            if not line.startswith("MAKO_MONGODB_LISTEN="):
                raise RuntimeError(f"unexpected server output: {line}")
            address = line.split("=", 1)[1]
            wait_ready(address, child)
            yield address

    value = {"wide": Int64(9007199254740993), "decimal": Decimal128("1.25"),
             "binary": Binary(b"\x00\xff", 128)}
    with tempfile.TemporaryDirectory(prefix="mongodb-smoke-") as temporary:
        data = Path(temporary) / "mako"
        with (results / "server.log").open("w") as log, server(data, log) as address:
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
            node_script = Path(paths["node_project"]) / "storage-smoke.mjs"
            shutil.copyfile(Path(__file__).with_suffix(".mjs"), node_script)
            node = subprocess.run([paths["node"], str(node_script), address], check=True,
                                  capture_output=True, text=True)
            node_result = json.loads(node.stdout)
            assert node_result == {"node_scenarios": 2}
        with (results / "restart.log").open("w") as log, server(data, log) as address:
            with client(address) as connection:
                for stable in (False, True):
                    collection = connection.storage_smoke[f"python_{stable}"]
                    assert collection.count_documents({}) == 2
                    assert collection.find_one({"_id": 1}) == {"_id": 1, "k": "a", "n": 3, **value}
                assert connection.storage_smoke.node_plain.count_documents({}) == 2
                assert connection.storage_smoke.node_stable.count_documents({}) == 2
    result = {"python_scenarios": 2, **node_result, "durable_restart": True,
              "binary_sha256": hashlib.file_digest(binary.open("rb"), "sha256").hexdigest()}
    record.write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result), flush=True)


if __name__ == "__main__":
    main()
