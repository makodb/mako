"""Retryable GridFS metadata reads by ID or by a chosen filename revision."""

from dataclasses import dataclass, replace

from .client import ClientHistory
from .grid_client import Bucket, exact
from .gridfs import File, oid
from .stable_client import ordinary
from .terms import Binary, Contains, Kind, Long, Millis, require


SUITE = "retryable_reads/unified/gridfs-download"
CODES = (11600, 11602, 10107, 13435, 13436, 189, 91, 7, 6, 89, 9001)
FIRST = File(oid(1), "abc", b"\x11", 4, {})
FILES = ((FIRST, 0), (File(oid(3), "abc", b"\x33", 4, {}), 200),
         (File(oid(5), "abc", b"\x22", 4, {}), 100))
SPECIAL = frozenset(("client.grid_handle", "client.grid_revision", "client.grid_readv",
                     "client.grid_retry", "client.grid_seed", "client.grid_inject"))


def documents(files):
    records = [{**f.info(Millis(time)), "length": len(f.data)} for f, time in files]
    chunks = [{"_id": oid(i * 2 + 2), **part} for i, (file, _) in enumerate(files) for part in file.chunks()]
    return records, chunks


def seed(bucket, files):
    for name, docs in zip((bucket.files, bucket.chunks), documents(files), strict=True):
        cmd = {"insert": name, "documents": docs, "ordered": True}
        result = {"reply": Contains({"insertedCount": len(docs)})}
        bucket.call("collection_insert_many", "seed", [cmd], result=result, collection=name, documents=docs)


class Named(Bucket):
    """Compose the by-name operation from the public file handle API."""

    def __init__(self, name, files):
        self.collections(name)
        seed(self, files)
        _, look_files, create_files, look_chunks, create_chunks = self.setup()
        self.call("client_get_gridfs", "handle", [look_chunks, create_chunks, look_files, create_files], prefix=name)

    def open(self, files, revision):
        require(type(revision) is int and -len(files) <= revision < len(files), "available revision")
        direction = -1 if revision < 0 else 1
        offset = -1 - revision if revision < 0 else revision
        file, _ = sorted(files, key=lambda pair: pair[1], reverse=direction < 0)[offset]
        opts = {"sort": {"uploadDate": direction}}
        if offset:
            opts["skip"] = offset
        selector = {"filename": file.filename}
        cmd = {"find": self.files, "filter": selector, **opts, "limit": 1}
        self.call("gridfs_find_one_with_opts", "revision", [cmd], filter=selector, opts=opts)
        return file

    def read(self, file):
        self.call("gridfs_file_get_id", "readv", result={"id": file.id})
        query = {**exact("files_id", file), "n": {"$gte": 0}}
        cmd = {"find": self.chunks, "filter": query, "sort": {"n": 1}, "projection": {"n": 1, "data": 1, "_id": 0}}
        for data, events in [(file.data, [cmd]), (b"", [])]:
            self.call("gridfs_file_readv", "readv", events, result={"data": Binary(data), "count": Long(len(data))})
        self.call("gridfs_file_error", "readv", result={"hasError": False})
        self.call("gridfs_file_destroy", "readv")

    def finish(self):
        self.call("gridfs_destroy", "handle")
        return ClientHistory("driver-" + self.name, tuple(self.calls))


@dataclass(frozen=True)
class Download:
    named: bool
    index: int
    code: int | None = None
    count: int = 0
    enabled: bool = True

    @property
    def suite(self):
        return SUITE + ("ByName" if self.named else "") + ("-serverErrors" if self.code else "")

    @property
    def name(self):
        return "grid_retry_" + ("name" if self.named else "id") + ("_code_" if self.code else "_net_") + str(self.index)

    def faults(self):
        require(self.code is None or self.code in CODES, "retryable GridFS code")
        require(type(self.count) is int and 0 <= self.count <= 1 + int(self.enabled), "reachable find faults")
        return [self.code or "close"] * self.count

    def compile(self):
        faults = self.faults()
        success = self.count < (2 if self.enabled else 1)
        occurrences = 1 + int(bool(faults) and self.enabled)
        if self.named:
            bucket = Named(self.name, FILES[:1])
            file = bucket.open(FILES[:1], -1)
            offset = len(bucket.calls) - 1
            if success:
                bucket.read(file)
        else:
            bucket = Bucket(self.name, default_chunk=True)
            seed(bucket, FILES[:1])
            offset = len(bucket.calls)
            if success:
                bucket.download(FIRST)
            else:
                find = {"find": bucket.files, "filter": exact("_id", FIRST)}
                bucket.call("gridfs_bucket_open_download_stream", "open", [find], id=FIRST.id)
        call = bucket.calls[offset]
        rules = (*call.rules, "client.grid_retry")
        request = dict(call.request)
        fields = {"success": success, "events": call.expect.fields["events"] * occurrences}
        if faults:
            request["findFaults"] = faults
            fields["findFaultsApplied"] = faults
            rules += ("client.grid_inject",)
        if not success:
            error = {"server": True, "code": Long(self.code)} if self.code else {"streamSocket": True}
            fields["error"] = Contains({**error, "message": Kind.NONEMPTY})
        expect = Contains(fields, ("error",) if success else ())
        bucket.calls[offset] = replace(call, rules=rules, request=request, expect=expect)
        return replace(bucket.finish(), profile="replica", retry_reads=self.enabled), offset


def cases():
    for named in (False, True):
        yield Download(named, 0)
        yield Download(named, 1, count=1)
        yield Download(named, 2, count=1, enabled=False)
        yield Download(named, 3, count=2)
        for index, code in enumerate(CODES):
            yield Download(named, index, code, 1)
        yield Download(named, len(CODES), 10107, 2)
        yield Download(named, len(CODES) + 1, 10107, 1, False)


def programs():
    for case in cases():
        yield case.compile()[0]
    for index, revision in enumerate((-1, -2, 0, 1)):
        bucket = Named("grid_revision_" + str(index), FILES)
        bucket.read(bucket.open(FILES, revision))
        yield replace(bucket.finish(), profile="replica", retry_reads=True)


def histories():
    return tuple(ordinary(programs()))
