"""Unified runner bucket examples with pre-existing files and generated upload ids."""

from dataclasses import replace

from . import grid_client, gridfs, stable_client
from .terms import Binary, Bind, Contains, Kind, Long, Millis, Number, Ref, require


ORIGINAL = gridfs.File(gridfs.oid(5), "length-10", bytes.fromhex("112233445566778899aa"), 4, {})
NEW = gridfs.File(Ref("oid0", Kind.OBJECT_ID), "filename", ORIGINAL.data[:5], 4, None)
RULES = {"client.grid_runner_setup", "client.grid_runner_upload", "client.grid_runner_readback"}


def seed(bucket):
    file = {**ORIGINAL.info(Millis(0)), "length": len(ORIGINAL.data),
            "md5": "57d83cd477bfb1ccd975ab33d827a92b", "contentType": "application/octet-stream", "aliases": []}
    chunks = [{"_id": gridfs.oid(5 + p["n"]), **p} for p in ORIGINAL.chunks()]
    for name, docs in ((bucket.files, [file]), (bucket.chunks, chunks)):
        command = {"insert": name, "documents": docs, "ordered": True}
        bucket.call("collection_insert_many", "runner_setup", [command], collection=name, documents=docs,
                    result={"reply": Contains({"insertedCount": len(docs)})})


def find(bucket, collection, rows, selector, **opts):
    command = {"find": collection, "filter": selector, **opts}
    if "limit" in command:
        command["limit"] = Number(opts["limit"], True)
    bucket.call("collection_find_with_opts", "runner_readback", [command], collection=collection,
                filter=selector, opts=opts, result={"rows": rows})


def upload(bucket):
    bucket.call("gridfs_bucket_open_upload_stream", "runner_upload", filename=NEW.filename,
                opts={"chunkSizeBytes": NEW.size}, result={"id": Bind(NEW.id.name, NEW.id.kind)})
    first, last = NEW.chunks()
    bucket.call("stream_write", "write", [*bucket.setup(), bucket.part(first)], also=("indexes",),
                data=Binary(NEW.data), result={"count": Long(len(NEW.data))})
    row = grid_client.record(NEW)
    timestamp = Ref("uploadedAt", Kind.WALL_TIME)
    sent = replace(row, fields={**row.fields, "uploadDate": Bind(timestamp.name, timestamp.kind)})
    bucket.call("stream_close", "save", [bucket.part(last), {"insert": bucket.files, "documents": [sent]}],
                result={"status": 0})
    bucket.status()
    bucket.call("stream_destroy", "bucket")
    saved = replace(row, fields={**row.fields, "uploadDate": timestamp})
    find(bucket, bucket.files, [saved], {}, sort={"uploadDate": -1}, limit=1)
    chunks = [Contains({"_id": Kind.OBJECT_ID, **part}) for part in (first, last)]
    find(bucket, bucket.chunks, chunks, {"_id": {"$gt": gridfs.oid(7)}}, sort={"n": 1})


def program(index):
    require(index in range(5), "unknown runner bucket case")
    bucket = grid_client.Bucket("grid_runner_" + str(index), default_chunk=True)
    seed(bucket)
    if index == 0:
        bucket.delete(ORIGINAL)
        for name in (bucket.files, bucket.chunks):
            find(bucket, name, [], {}, sort={"_id": 1})
    elif index == 1:
        bucket.download(ORIGINAL)
    elif index == 2:
        bucket.download(replace(ORIGINAL, id=gridfs.oid(0)), missing=True)
    elif index == 3:
        damage = bucket.damage(ORIGINAL, [{"n": 1, "data": None}])
        bucket.download(ORIGINAL, damage=damage)
    else:
        upload(bucket)
    return bucket.finish()


def histories():
    return list(stable_client.ordinary(program(i) for i in range(5)))
