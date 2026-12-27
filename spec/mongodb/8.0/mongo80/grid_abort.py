"""GridFS prose test 1. Abort a second stream and preserve a completed upload."""

from dataclasses import replace

from . import catalog_client, grid_client, grid_ids, stable_client
from .gridfs import File
from .terms import Binary, Bind, Contains, Kind, Long, Ref, same_pattern


SUITE = "grid-prose"
BUCKET = "grid_abort_literal"
NAME = "driver-" + BUCKET
RULE = "client.grid_prose_abort"
FIRST = File(Ref("completeFile", Kind.OBJECT_ID), "file1", b"file1 contents", 255 * 1024, None)
NEXT = File(grid_ids.LITERAL, "file2", b"data", 2, None)


def complete(bucket):
    bucket.call("gridfs_bucket_open_upload_stream", "prose_abort", filename=FIRST.filename, opts={},
                keepUploadId=True, result={"id": Bind(FIRST.id.name, FIRST.id.kind)})
    bucket.call("stream_write", "write", bucket.setup(), data=Binary(FIRST.data), also=("indexes",),
                result={"count": Long(len(FIRST.data))})
    chunk, = FIRST.chunks()
    saved = grid_client.record(FIRST)
    uploaded = Ref("savedTime", Kind.WALL_TIME)
    identity = Ref("savedChunk", Kind.OBJECT_ID)
    meta = replace(saved, fields={**saved.fields, "uploadDate": Bind(uploaded.name, uploaded.kind)})
    part = Contains({"_id": Bind(identity.name, identity.kind), **chunk})
    bucket.call("stream_close", "save", [{"insert": bucket.chunks, "documents": [part]},
                                         {"insert": bucket.files, "documents": [meta]}], result={"status": 0})
    bucket.status()
    bucket.call("stream_destroy", "bucket")
    return (replace(saved, fields={**saved.fields, "uploadDate": uploaded}), {"_id": identity, **chunk})


def history():
    bucket = grid_client.Bucket(BUCKET, default_chunk=True)
    for name in (bucket.files, bucket.chunks):
        bucket.calls.append(catalog_client.drop_for_setup(name, RULE))
    meta, chunk = complete(bucket)
    bucket.call("gridfs_bucket_open_upload_stream_with_id", "bucket", filename=NEXT.filename,
                id=NEXT.id, opts={"chunkSizeBytes": NEXT.size})
    bucket.call("stream_write", "write", [bucket.part(part) for part in NEXT.chunks()],
                data=Binary(NEXT.data), result={"count": Long(len(NEXT.data))})
    bucket.call("gridfs_bucket_abort_upload", "abort", [grid_client.chunk_delete(bucket.chunks, NEXT)],
                also=("prose_abort",))
    bucket.call("stream_destroy", "bucket")
    start = len(bucket.calls)
    bucket.download(FIRST)
    call = bucket.calls[start]
    bucket.calls[start] = replace(call, request={"api": call.request["api"], "useUploadId": True})
    bucket.download(NEXT, missing=True)
    for name, row in ((bucket.files, meta), (bucket.chunks, chunk)):
        bucket.call("collection_find_with_opts", "prose_abort", [{"find": name, "filter": {}}],
                    collection=name, filter={}, result={"rows": [row]})
    return next(stable_client.ordinary([bucket.finish()]))


def histories():
    return [history()]


def registered(plan):
    return plan.name == NAME and same_pattern(history(), plan)
