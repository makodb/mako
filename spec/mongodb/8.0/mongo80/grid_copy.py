"""Whole-file transfers on streams owned by the application."""

from .grid_client import Bucket, chunk_delete, exact, issue
from .gridfs import File, oid
from .terms import Binary, Bind, Contains, Kind, Long, Ref, require


SUITE = "grid-copy"
APIS = {"mongoc_gridfs_bucket_" + f for f in (
    "upload_from_stream", "upload_from_stream_with_id", "download_to_stream")}
GENERATED = Ref("copiedId", Kind.OBJECT_ID)
DATE = Ref("copyTime", Kind.WALL_TIME)


def bind(ref):
    return Bind(ref.name, ref.kind, fresh=True)


class Copy(Bucket):
    """One file per bucket, so a scan can also detect unexpected rows."""

    def open_file(self, *, data=None, fault=False):
        args = {"source": data is not None, "wrongDirection": fault}
        if data is not None and not fault:
            args["data"] = Binary(data)
        self.call("stream_file_new", "caller", **args)
        self.descriptor(True)

    def descriptor(self, opened):
        self.call("stream_file_get_fd", "caller",
                  result={"original": opened, "open": opened, "invalidated": not opened})

    def release(self, *, destination=None, eof=False):
        self.descriptor(True)
        if eof:
            self.call("stream_read", "caller", callerFile=True, size=1,
                      result={"count": Long(0), "data": Binary(b"")})
        if destination is not None:
            self.call("stream_flush", "caller_flush", callerFile=True, result={"status": 0})
            self.descriptor(True)
        self.call("stream_close", "caller", callerFile=True, result={"status": 0})
        self.descriptor(False)
        if destination is not None:
            result = {"count": Long(len(destination)), "data": Binary(destination)}
            self.call("stream_destroy", "caller", callerFile=True, result=result)
        else:
            self.call("stream_destroy", "caller", callerFile=True, absent=("count", "data"))

    def send(self, file, *, fault=False):
        generated = file.id == GENERATED
        require(not generated or not fault, "abort uses a known file id")
        self.open_file(data=file.data, fault=fault)
        opts = {"chunkSizeBytes": file.size, "metadata": file.metadata}
        args = {"filename": file.filename, "opts": opts}
        api = "gridfs_bucket_upload_from_stream"
        if not generated:
            args["id"] = file.id
            api += "_with_id"
        if fault:
            self.call(api, "source_error", [chunk_delete(self.chunks, file)], **args,
                      success=False, result={"error": issue("stream")}, absent=("id",))
            self.release()
            self.inspect(file, empty=True)
            return

        commands = self.setup() if file.data else []
        also = ["indexes"] if commands else []
        chunks = []
        for part in file.chunks():
            ref = Ref("part" + str(part["n"]), Kind.OBJECT_ID)
            chunks.append(Contains({"_id": ref, **part}))
            parent = bind(file.id) if generated and not part["n"] else file.id
            row = Contains({"_id": bind(ref), **part, "files_id": parent})
            commands.append({"insert": self.chunks, "documents": [row]})
        identity = bind(file.id) if generated and not chunks else file.id
        info = Contains({**file.info(bind(DATE)), "_id": identity}, ("md5",))
        commands.append({"insert": self.files, "documents": [info]})
        if generated:
            also.append("copy_id")
        self.call(api, "copy_in", commands, **args, also=also, result={"id": file.id} if generated else {},
                  absent=() if generated else ("id",))
        self.release(eof=True)
        saved = Contains(file.info(DATE), ("md5",))
        self.call("gridfs_bucket_find", "copy_check", [{"find": self.files, "filter": {}}],
                  filter={}, result={"rows": [saved]})
        ordered = {"sort": {"n": 1}}
        self.call("collection_find_with_opts", "copy_check", [{"find": self.chunks, "filter": {}, **ordered}],
                  collection=self.chunks, filter={}, opts=ordered, result={"rows": chunks})

    def receive(self, file, *, missing=False, fault=False):
        require(not fault or (not missing and file.data), "destination error needs a write")
        self.open_file(fault=fault)
        commands = [{"find": self.files, "filter": exact("_id", file)}]
        if not missing and file.data:
            commands.append({"find": self.chunks, "filter": exact("files_id", file), "sort": {"n": 1}})
        args = {"useGenerated": True} if file.id == GENERATED else {"id": file.id}
        result = {"error": issue("stream" if fault else "file")} if fault or missing else {}
        self.call("gridfs_bucket_download_to_stream", "destination_error" if fault else "copy_out",
                  commands, **args, success=not (fault or missing), result=result)
        self.release(destination=None if fault else (b"" if missing else file.data))


def histories():
    for name, length, size, generated in (
        ("empty", 0, 8, True), ("one", 1, 2, False), ("exact", 1024, 256, False),
        ("remainder", 1051, 257, True), ("errors", 513, 128, False),
    ):
        bucket = Copy("grid_copy_" + name)
        data = bytes(i % 256 for i in range(length))
        file = File(GENERATED if generated else oid(71), "transfer.bin", data, size, {"case": name})
        if name == "errors":
            bucket.receive(file, missing=True)
            bucket.send(file, fault=True)
        bucket.send(file)
        if name == "errors":
            bucket.receive(file, fault=True)
        bucket.receive(file)
        yield bucket.finish()
