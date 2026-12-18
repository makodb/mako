"""Exchange files through both official GridFS drivers on each local server."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from gridfs import GridFSBucket
from gridfs.errors import NoFile
from pymongo.server_api import ServerApi


def payload(length):
    return bytes((i * 37 + 11) % 256 for i in range(length))


def upload(db, sizes):
    bucket = GridFSBucket(db, chunk_size_bytes=1024)
    for length in sizes:
        data = payload(length)
        bucket.upload_from_stream_with_id(f"py-{length}", f"input-{length}", data,
                                          metadata={"writer": "python", "size": length})
        assert db.fs.chunks.count_documents({"files_id": f"py-{length}"}) == (length + 1023) // 1024
    pending = bucket.open_upload_stream_with_id("incomplete", "partial")
    pending.write(payload(3000))
    pending.abort()
    assert db.fs.chunks.count_documents({"files_id": "incomplete"}) == 0
    assert db.fs.files.count_documents({"_id": "incomplete"}) == 0
    indexes = db.fs.chunks.index_information()
    assert any(spec["key"] == [("files_id", 1), ("n", 1)] and spec.get("unique") for spec in indexes.values())


def receive(db, sizes, stable):
    bucket = GridFSBucket(db)
    results = []
    for length in sizes:
        key = f"js-{length}"
        with bucket.open_download_stream(key) as reader:
            assert reader.metadata == {"writer": "node", "size": length}
            assert reader.chunk_size == 997
            assert reader.length == length
            data = reader.read()
            assert data == payload(length)[::-1]
            if length > 1024:
                reader.seek(989)
                assert reader.read(40) == data[989:1029]
        with bucket.open_download_stream_by_name(f"renamed-{length}") as reader:
            assert reader.read() == data
        if not stable:
            assert db.command({"filemd5": key, "root": "fs"}) == {
                "numChunks": (length + 996) // 997,
                "md5": hashlib.md5(data, usedforsecurity=False).hexdigest(),
                "ok": 1.0,
            }
        results.append(hashlib.sha256(data).hexdigest())
        bucket.delete(key)
        assert db.fs.chunks.count_documents({"files_id": key}) == 0
        try:
            bucket.open_download_stream(key)
        except NoFile:
            pass
        else:
            raise AssertionError(f"deleted GridFS file {key} still visible")
    assert db.fs.files.count_documents({}) == db.fs.chunks.count_documents({}) == 0
    return results


def gridfs_cases(addresses, client):
    paths = json.loads((Path(os.environ["CARGO_TARGET_DIR"]) / "mongo-tools/paths.json").read_text())
    sizes = [0, 1, 996, 997, 998, 1023, 1024, 1025, 2048, 8193, 65539]
    with tempfile.TemporaryDirectory(dir=paths["node_project"]) as temporary:
        script = Path(temporary) / "gridfs_exchange.mjs"
        shutil.copyfile(Path(__file__).with_name(script.name), script)
        for stable in (False, True):
            results = []
            for address in addresses:
                options = {"server_api": ServerApi("1", strict=True)} if stable else {}
                with client(address, **options) as connection:
                    db = connection.gridfs_exchange
                    connection.drop_database(db.name)
                    upload(db, sizes)
                    subprocess.run([paths["node"], str(script), address, json.dumps(sizes), json.dumps(stable)],
                                   check=True, timeout=60)
                    results.append(receive(db, sizes, stable))
            assert results[0] == results[1]
    return 2 * len(sizes)
