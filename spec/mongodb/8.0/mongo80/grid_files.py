"""Public GridFS file handles in libmongoc 2.6.1, independent of the bucket API."""

from dataclasses import replace

from . import grid_retries, gridfs, stable_client
from .catalog_client import CatalogClient
from .client import ClientHistory
from .grid_client import Bucket, chunk_delete, exact, issue
from .terms import Bag, Binary, Bind, Contains, Kind, Long, Number, Ref, ok, require


SUITE = "grid-files"
PREFIX = "grid_files_"
CONTROL = (gridfs.File(gridfs.oid(21), "other", b"!", 4, {}), 300)
DATE = Ref("openedAt", Kind.WALL_TIME)
GENERATED = Ref("newFile", Kind.OBJECT_ID)
ATTRIBUTES = {"content_type": "application/octet-stream", "aliases": ["first", "second"]}


def upsert(collection, query, update):
    return {"update": collection, "updates": [{"q": query, "u": update, "upsert": True, "multi": False}]}


def attributes(file):
    return {"filename": file.filename, "md5": file.legacy_digest, **ATTRIBUTES, "metadata": file.metadata}


def record(file):
    return {**file.info(DATE), "md5": file.legacy_digest, "contentType": ATTRIBUTES["content_type"],
            "aliases": ATTRIBUTES["aliases"]}


def by_name(bucket, ids):
    find = {"find": bucket.files, "filter": {"filename": "abc"}, "projection": {"_id": 1}}
    deletes = [{"delete": name, "ordered": False,
                "deletes": [{"q": {field: {"$in": ids}}, "limit": 0}]}
               for name, field in ((bucket.files, "_id"), (bucket.chunks, "files_id"))]
    return [find, *deletes]


class Files(Bucket):
    def __init__(self, label, others=()):
        self.collections(PREFIX + label)
        grid_retries.seed(self, (CONTROL, *others))
        _, files, make_files, chunks, make_chunks = self.setup()
        self.call("client_get_gridfs", "handle", [chunks, make_chunks, files, make_files], prefix=self.name)
        for part in ("files", "chunks"):
            self.call("gridfs_get_" + part, "files_owner", result={"name": getattr(self, part)})

    def finish(self):
        self.call("gridfs_destroy", "files_owner")
        return ClientHistory("driver-" + self.name, tuple(self.calls))

    def scan(self, file=None, *, unlinked=False):
        # Inspect every row, including the unrelated control. No assumptions
        # about the order of an unqualified find or generated chunk ids.
        records, chunks = grid_retries.documents((CONTROL,))
        if file:
            if not unlinked:
                records.append(record(file))
            chunks.extend({"_id": Kind.OBJECT_ID, **part} for part in file.chunks())
        rule = "files_unlinked" if unlinked else "files_scan"
        for name, rows in ((self.files, records), (self.chunks, chunks)):
            self.call("collection_find_with_opts", rule, [{"find": name, "filter": {}}],
                      collection=name, filter={}, opts={}, result={"rows": Bag(rows)})

    def get(self, key, expected, rule="files_attributes"):
        self.call("gridfs_file_get_" + key, rule, result={"id" if key == "id" else "value": expected})

    def position(self, offset):
        self.call("gridfs_file_tell", "files_seek", result={"position": Long(offset)})

    def seek(self, origin, delta, offset, *, valid=True):
        self.call("gridfs_file_seek", "files_seek", origin=origin, delta=Long(delta), success=valid,
                  result={"status": 0 if valid else -1, "invalid": not valid})
        self.position(offset)

    def release(self):
        self.call("gridfs_file_error", "files_reopen", result={"hasError": False})
        self.call("gridfs_file_destroy", "files_owner")

    def create(self, file, source):
        opts = {"filename": "initial"}
        if file.size != 255 * 1024:
            opts["chunkSize"] = file.size
        if source:
            require(0 < len(file.data) < file.size, "one buffered page")
            self.call("stream_file_new", "files_source", source=True, wrongDirection=False, data=Binary(file.data))
            self.call("gridfs_create_file_from_stream", "files_source", **opts, result={"released": True})
        else:
            self.call("gridfs_create_file", "files_new", **opts)
        self.position(0)
        self.get("filename", "initial", "files_new")
        self.get("id", Bind(GENERATED.name, GENERATED.kind), "files_new")
        self.get("length", Long(len(file.data) if source else 0), "files_new")
        self.get("chunk_size", file.size, "files_new")
        self.get("upload_date", Bind(DATE.name, DATE.kind), "files_new")
        if file.id != GENERATED:
            self.call("gridfs_file_set_id", "files_id", id=file.id)
            self.get("id", file.id, "files_id")
        for key, value in attributes(file).items():
            self.call("gridfs_file_set_" + key, "files_attributes", value=value)
            self.get(key, value)

    def info(self, file):
        fields = record(file)
        del fields["_id"]
        return upsert(self.files, exact("_id", file), {"$set": fields})

    def page(self, file, part):
        selector = {**exact("files_id", file), "n": part["n"]}
        return upsert(self.chunks, selector, part)

    def initial_writes(self, file):
        pages = file.chunks()
        require(len(pages) <= 2, "at most one page boundary during writev")
        if len(pages) != 2:
            return []
        first = replace(file, data=file.data[:file.size])
        return [self.page(file, pages[0]), self.info(first)]

    def initial_save(self, file):
        # flush_page calls save with no active page, then the original
        # save proceeds with its own metadata upsert. A clean save is local.
        pages = file.chunks()
        pending = [self.page(file, pages[-1]), self.info(file)] if pages else []
        return [*pending, self.info(file)]

    def save(self, file, source):
        pages = file.chunks()
        if pages and not source:
            buffers = [Binary(b) for b in (file.data[:1], file.data[1:]) if b]
            self.call("gridfs_file_writev", "files_write", self.initial_writes(file), buffers=buffers,
                      result={"count": Long(len(file.data))})
            self.position(len(file.data))
            self.get("length", Long(len(file.data)))
        self.call("gridfs_file_save", "files_save", self.initial_save(file))
        self.call("gridfs_file_save", "files_save")
        self.call("gridfs_file_set_id", "files_id", id=gridfs.oid(90), success=False,
                  result={"error": issue("protocol")})
        self.get("id", file.id, "files_id")
        self.release()
        self.scan(file)

    def lookup(self, file, present):
        cmd = {"find": self.files, "filter": {"filename": file.filename}, "limit": 1}
        self.call("gridfs_find_one_by_filename", "files_reopen", [cmd], filename=file.filename, success=present)

    def read_chunks(self, file, first):
        query = {**exact("files_id", file), "n": {"$gte": first}}
        return {"find": self.chunks, "filter": query, "sort": {"n": 1},
                "projection": {"n": 1, "data": 1, "_id": 0}}

    def reopen(self, file):
        self.lookup(file, True)
        self.get("id", file.id, "files_id")
        for key, value in attributes(file).items():
            self.get(key, value)
        self.get("chunk_size", file.size)
        self.get("length", Long(len(file.data)))
        self.get("upload_date", DATE)
        self.position(0)
        self.seek("end", 0, len(file.data))
        self.seek("set", -1, len(file.data), valid=False)
        self.seek("current", -len(file.data), 0)
        commands = [self.read_chunks(file, 0)] if file.data else []
        for data, events in ((file.data, commands), (b"", [])):
            self.call("gridfs_file_readv", "files_reopen", events, minimum=256,
                      result={"data": Binary(data), "count": Long(len(data))})
            self.position(len(file.data))
        self.seek("set", 0, 0)
        edited = replace(file, metadata={"edition": 2})
        self.call("gridfs_file_set_metadata", "files_attributes", value=edited.metadata)
        self.call("gridfs_file_save", "files_save", [self.info(edited)])
        self.scan(edited)
        delete = {"delete": self.files, "deletes": [Contains({"q": exact("_id", file), "limit": 1})]}
        self.call("gridfs_file_remove", "files_remove", [delete, chunk_delete(self.chunks, file)])
        self.release()
        self.lookup(file, False)
        self.scan()

    def listing(self, broken=False):
        selector = {"filename": "abc"}
        opts = {"sort": {"uploadDate": 1}}
        self.call("gridfs_find_with_opts", "files_list", filter=selector, opts=opts)
        events = [{"find": self.files, "filter": selector, **opts}]
        if not broken:
            for file, _ in sorted(grid_retries.FILES, key=lambda pair: pair[1]):
                self.call("gridfs_file_list_next", "files_list", events, result={"found": True})
                self.get("id", file.id, "files_list")
                self.release()
                events = []
        self.call("gridfs_file_list_next", "files_list", events, result={"found": False})
        result = {"hasError": broken}
        if broken:
            result["error"] = issue("corrupt")
        self.call("gridfs_file_list_error", "files_list", result=result)
        self.call("gridfs_file_list_destroy", "files_list")

    def remove_all(self, revisions, *, direct):
        for selected in (revisions, ()):
            ids = [file.id for file, _ in selected]
            find, *deletes = by_name(self, ids)
            if direct:
                # Construct both requests from the original seed. Observed
                # identifiers cannot supply the next request or its expected count.
                self.call("collection_find_with_opts", "files_direct", [find], collection=self.files,
                          filter=find["filter"], opts={"projection": find["projection"]},
                          result={"rows": Bag([{"_id": id} for id in ids])})
                counts = (len(ids), sum(len(file.chunks()) for file, _ in selected))
                for cmd, n in zip(deletes, counts, strict=True):
                    self.call("client_command_simple", "files_direct", [cmd], command=cmd,
                              database="contract", result={"reply": ok(n=Number(n, True))})
            else:
                require(len(ids) <= 1, "multiple ids require the strict driver peer")
                self.call("gridfs_remove_by_filename", "files_by_name", [find, *deletes], filename="abc")
            self.scan()
        self.call("gridfs_drop", "files_drop", [{"drop": self.files}, {"drop": self.chunks}])
        catalog = CatalogClient(self.name)
        for name in (self.files, self.chunks):
            catalog.collection = name
            catalog.record("database_has_collection", "client.collection_exists",
                           {"listCollections": 1, "filter": {"name": name}}, exists=False,
                           errorDomain=0, errorCode=0, errorMessage="")
        self.calls.extend(catalog.calls)


def programs(rows):
    for i, original in enumerate(gridfs.examples(rows)):
        source = i == 6
        # Leave the generated id in place on the stream path. Exercise
        # the default chunk size on an empty file and a string id on one.
        file = replace(original, id=GENERATED if source else "literal" if i == 2 else original.id,
                       size=255 * 1024 if not original.data else original.size,
                       metadata=original.metadata or {"edition": 1})
        bucket = Files("stream" if source else str(len(file.data)))
        bucket.create(file, source)
        bucket.save(file, source)
        bucket.reopen(file)
        yield bucket.finish()
    bucket = Files("revisions", grid_retries.FILES)
    bucket.listing()
    bucket.remove_all(grid_retries.FILES, direct=True)
    yield bucket.finish()
    one = grid_retries.FILES[:1]
    bucket = Files("single", one)
    bucket.remove_all(one, direct=False)
    yield bucket.finish()
    bucket = Files("damaged")
    damaged = {**grid_retries.documents(grid_retries.FILES)[0][0], "chunkSize": 0}
    bucket.call("collection_insert_many", "seed", [{"insert": bucket.files, "documents": [damaged], "ordered": True}],
                collection=bucket.files, documents=[damaged], result={"reply": Contains({"insertedCount": 1})})
    bucket.listing(broken=True)
    yield bucket.finish()


def histories(rows):
    return tuple(stable_client.ordinary(programs(rows)))
