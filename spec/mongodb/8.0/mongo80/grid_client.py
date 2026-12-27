"""Public libmongoc GridFS stream results and command-started histories."""

from .client import Call, ClientHistory, event
from .gridfs import CHUNK_KEYS, FILE_KEYS, File, examples
from .terms import Binary, Contains, IfPresent, Kind, Long, ObjectId, require


def issue(cause):
    return Contains({"domain": "gridfs", "kind": cause, "message": Kind.NONEMPTY})


def exact(key, file):
    return {key: {"$eq": file.id}}


def chunk_delete(collection, file):
    return {"delete": collection, "deletes": [Contains({"q": exact("files_id", file), "limit": 0})]}


def record(file):
    doc = file.info(Kind.WALL_TIME)
    if file.metadata is None:
        doc["metadata"] = IfPresent({})
    return Contains(doc, ("md5",))


class Bucket:
    def collections(self, name):
        self.calls = []
        self.name = name
        self.files, self.chunks = name + ".files", name + ".chunks"
        self.indexed = False

    def __init__(self, name, *, default_chunk=False):
        self.collections(name)
        opts = {"bucketName": name}
        if not default_chunk:
            opts["chunkSizeBytes"] = 8
        self.call("gridfs_bucket_new", "bucket", opts=opts)

    def call(self, api, rule, commands=(), *, also=(), success=True, result=None, absent=(), **args):
        events = [event(cmd) for cmd in commands]
        rules = tuple("client.grid_" + item for item in (rule, *also))
        if events:
            rules += ("client.monitor",)
        expected = {"success": success, "events": events, **(result or {})}
        missing = absent if "error" in expected else ("error", *absent)
        self.calls.append(Call(rules, events[0]["name"] if events else None,
                               {"api": "mongoc_" + api, **args}, Contains(expected, missing)))

    def setup(self):
        return [{"find": self.files, "filter": {"_id": 1}, "singleBatch": True, "limit": 1},
                {"listIndexes": self.files},
                {"createIndexes": self.files, "indexes": [Contains({"key": FILE_KEYS, "name": "filename_1_uploadDate_1"})]},
                {"listIndexes": self.chunks},
                {"createIndexes": self.chunks, "indexes": [Contains({"key": CHUNK_KEYS, "unique": True,
                                                                      "name": "files_id_1_n_1"})]}]

    def status(self, error=None):
        result = {"hasError": error is not None}
        if error:
            result["error"] = issue(error)
        self.call("gridfs_bucket_stream_error", "status", result=result)

    def part(self, chunk):
        row = Contains({"_id": Kind.OBJECT_ID, **chunk})
        return {"insert": self.chunks, "documents": [row]}

    def upload(self, file, *, abort=False):
        opts = {"chunkSizeBytes": file.size}
        if file.metadata is not None:
            opts["metadata"] = file.metadata
        self.call("gridfs_bucket_open_upload_stream_with_id", "bucket", id=file.id,
                  filename=file.filename, opts=opts)
        # Split before the first complete chunk. Elide zero-byte writes.
        offset = 0
        parts = file.chunks()
        for data in (file.data[:1], file.data[1:]):
            if not data:
                continue
            commands = [] if self.indexed else self.setup()
            rules = () if self.indexed else ("indexes",)
            self.indexed = True
            before = offset // file.size
            offset += len(data)
            commands.extend(self.part(p) for p in parts[before:offset // file.size])
            self.call("stream_write", "write", commands, data=Binary(data), also=rules,
                      result={"count": Long(len(data))})
        if abort:
            require(offset >= file.size, "abort after at least one chunk was sent")
            self.call("gridfs_bucket_abort_upload", "abort", [chunk_delete(self.chunks, file)])
            self.call("stream_write", "aborted", data=Binary(b"x"), success=False, result={"count": Long(-1)})
            self.status("protocol")
        else:
            commands = [self.part(p) for p in parts[offset // file.size:]]
            commands.append({"insert": self.files, "documents": [record(file)]})
            self.call("stream_close", "save", commands, result={"status": 0})
            self.status()
        self.call("stream_destroy", "bucket")

    def inspect(self, file, *, empty=False):
        query = exact("_id", file)
        self.call("gridfs_bucket_find", "find", [{"find": self.files, "filter": query}],
                  filter=query, result={"rows": [] if empty else [record(file)]})
        if empty:
            query = exact("files_id", file)
            self.call("collection_find_with_opts", "chunks", [{"find": self.chunks, "filter": query}],
                      collection=self.chunks, filter=query, result={"rows": []})

    def download(self, file, *, missing=False, damage=None):
        lookup = {"find": self.files, "filter": exact("_id", file)}
        self.call("gridfs_bucket_open_download_stream", "open", [lookup], id=file.id,
                  success=not missing, result={"error": issue("file")} if missing else {})
        if missing:
            return
        find = {"find": self.chunks, "filter": exact("files_id", file), "sort": {"n": 1}}
        if damage:
            self.call("stream_read", "broken", [find], size=len(file.data) + 1, success=False,
                      result={"count": Long(-1)}, absent=("data",))
            self.status(damage)
            self.call("stream_destroy", "bucket")
            return
        remaining = file.data
        for i, count in enumerate((3, len(remaining) + 1, 1)):
            data, remaining = remaining[:count], remaining[count:]
            events = [find] if i == 0 and file.data else []
            self.call("stream_read", "read", events, size=count,
                      result={"count": Long(len(data)), "data": Binary(data)})
        require(not remaining, "complete stream")
        self.status()
        self.call("stream_close", "read", result={"status": 0})
        self.call("stream_destroy", "bucket")

    def delete(self, file, *, missing=False):
        delete = {"delete": self.files, "deletes": [Contains({"q": exact("_id", file), "limit": 1})]}
        commands = [delete] if missing else [delete, chunk_delete(self.chunks, file)]
        self.call("gridfs_bucket_delete_by_id", "delete", commands, id=file.id, success=not missing,
                  result={"error": issue("file")} if missing else {})

    def damage(self, file, changes):
        # The driver suite sets up the two size changes in a bulk write.
        # Issue them separately in order before the same download.
        chunks = file.chunks()
        for change in changes:
            n = change["n"]
            selector = {"files_id": file.id, "n": n}
            if change["data"] is None:
                cmd = {"delete": self.chunks, "deletes": [Contains({"q": selector, "limit": 1})]}
                self.call("collection_delete_one", "damage", [cmd], collection=self.chunks, filter=selector,
                          result={"reply": Contains({"deletedCount": 1})})
                chunks[n] = None
            else:
                data = Binary(bytes.fromhex(change["data"]))
                update = {"$set": {"data": data}}
                cmd = {"update": self.chunks, "updates": [Contains({"q": selector, "u": update})]}
                self.call("collection_update_one", "damage", [cmd], collection=self.chunks, filter=selector,
                          update=update, result={"reply": Contains({"matchedCount": 1, "modifiedCount": 1})})
                chunks[n]["data"] = data
        for expected, actual in zip(file.chunks(), chunks, strict=True):
            if actual is None:
                return "chunk"
            if len(actual["data"].data) != len(expected["data"].data):
                return "corrupt"
        require(False, "malformed chunk expected")

    def finish(self):
        self.call("gridfs_bucket_destroy", "bucket")
        return ClientHistory("driver-" + self.name, tuple(self.calls))


def histories(rows):
    files = examples(rows)
    bucket = Bucket("grid_streams")
    # Create the indexes on the first write before the zero-length example.
    for file in files[::-1]:
        bucket.upload(file)
        bucket.inspect(file)
    for file in files:
        bucket.download(file)
        bucket.delete(file)
        bucket.inspect(file, empty=True)
    bucket.delete(files[0], missing=True)
    bucket.download(files[0], missing=True)
    yield bucket.finish()
    bucket = Bucket("grid_abort")
    bucket.upload(files[4], abort=True)
    bucket.inspect(files[4], empty=True)
    bucket.upload(files[4])
    bucket.download(files[4])
    yield bucket.finish()


def broken(rows):
    for row in rows:
        bucket = Bucket("grid_damage_" + str(row["line"]))
        file = File(ObjectId(bytes.fromhex(row["id"])), row["filename"], bytes.fromhex(row["data"]), row["size"], {})
        bucket.upload(file)
        bucket.download(file)
        cause = bucket.damage(file, row["changes"])
        bucket.download(file, damage=cause)
        yield bucket.finish()
