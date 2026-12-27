"""Index probes, existing GridFS files and query options on libmongoc buckets."""

from dataclasses import replace
from itertools import product

from . import bulk_counts, stable_client
from .client import ComparedCall, event
from .grid_client import Bucket
from .gridfs import CHUNK_KEYS, FILE_KEYS, File, oid
from .terms import Bag, Binary, Contains, Kind, Long, Millis, Number, OrderedDocument, ok, require


SUITE = "grid-catalog"
SEED = "client.grid_catalog_seed"
PROBE = "client.grid_catalog_probe"
READBACK = "client.grid_catalog_read"
NONEMPTY = "client.grid_nonempty"
UNIQUE = "client.grid_unique"
UNIQUE_READ = "client.grid_unique_read"
NUMBERS = {"int": 1, "long": Long(1), "double": 1.0}
NEW = File(oid(82), "new", b"abcde", 3, {"tag": "fresh"})


def secondary(keys, name, *, unique=False):
    return {"key": keys, "name": name, **({"unique": True} if unique else {})}


def seed(owner, table, indexes, *, before=1):
    if indexes:
        command = {"createIndexes": table, "indexes": indexes}
        owner.calls.append(bulk_counts.command(SEED, "contract", command, ok(numIndexesAfter=before + len(indexes))))


def load_files(owner, records):
    command = {"insert": owner.files, "documents": records}
    owner.calls.append(bulk_counts.command(SEED, "contract", command, ok(n=len(records))))


def catalog(table, specs):
    primary = {"key": {"_id": 1}, "name": "_id_"}
    rows = [Contains({**item, "v": 2, "key": OrderedDocument(item["key"])},
                     () if "unique" in item else ("unique",)) for item in [primary, *specs]]
    result = ok(cursor=Contains({"id": Long(0), "ns": "contract." + table, "firstBatch": Bag(rows)}))
    return bulk_counts.command(READBACK, "contract", {"listIndexes": table, "cursor": {}}, result)


def index_program(label, files, chunks, *, existing=None):
    """Present a known catalog before the first nonempty write to a new bucket."""
    owner = Bucket("grid_catalog_" + label)
    seed(owner, owner.files, files)
    seed(owner, owner.chunks, chunks)
    if existing is not None:
        load_files(owner, [{**File(oid(80), "old", b"", 3, {}).info(Millis(1234)), "_id": existing}])
    owner.call("gridfs_bucket_find", "find", [{"find": owner.files, "filter": {"filename": "new"}}],
               filter={"filename": "new"}, result={"rows": []})

    # C compares the ordered keys numerically and does not examine the
    # uniqueness flag when deciding to skip an existing chunks index.
    match_files = any(list(idx["key"].items()) == list(FILE_KEYS.items()) for idx in files)
    match_chunks = any(list(idx["key"].items()) == list(CHUNK_KEYS.items()) for idx in chunks)
    probe, list_files, add_files, list_chunks, add_chunks = owner.setup()
    commands = [probe]
    if existing != 1:
        commands.append(list_files)
        if not match_files:
            commands.append(add_files)
            files = [*files, secondary(FILE_KEYS, "filename_1_uploadDate_1")]
        commands.append(list_chunks)
        if not match_chunks:
            commands.append(add_chunks)
            chunks = [*chunks, secondary(CHUNK_KEYS, "files_id_1_n_1", unique=True)]
    missing_unique = match_chunks and not any(idx.get("unique") for idx in chunks)
    mark = len(owner.calls)
    owner.upload(NEW)
    write = owner.calls[mark + 1]
    require(write.request["api"] == "mongoc_stream_write" and NEW.size > 1, "buffer the first byte")
    write = replace(write, rules=tuple(r if r != "client.grid_indexes" else PROBE for r in write.rules))

    def prediction(cmds):
        return replace(write.expect, fields={**write.expect.fields, "events": [event(c) for c in cmds]})

    write = replace(write, expect=prediction(commands))
    if existing is not None and existing != 1:
        # Any nonempty files collection should suppress index maintenance.
        write = ComparedCall.alongside(write, NONEMPTY, prediction([{"find": owner.files}]))
    elif missing_unique:
        write = ComparedCall.alongside(write, UNIQUE, prediction([*commands, add_chunks]))
    owner.calls[mark + 1] = write
    owner.inspect(NEW)
    owner.download(NEW)
    owner.calls.append(catalog(owner.files, files))
    final = catalog(owner.chunks, chunks)
    if missing_unique:
        complete = catalog(owner.chunks, [*chunks, secondary(CHUNK_KEYS, "files_id_1_n_1", unique=True)])
        final = ComparedCall.alongside(final, UNIQUE_READ, complete.expect)
    owner.calls.append(final)
    if missing_unique:
        # An explicit control demonstrates that the same keys do permit
        # a second, uniquely constrained index under a different name.
        seed(owner, owner.chunks, [secondary(CHUNK_KEYS, "files_id_1_n_1", unique=True)], before=2)
        owner.calls.append(complete)
    return owner.finish()


def indexes():
    def spec(values, keys=FILE_KEYS, unique=False):
        return secondary(dict(zip(keys, values, strict=True)), "preexisting", unique=unique)

    f = [spec((1, 1))]
    c = [spec((1, 1), CHUNK_KEYS, True)]
    for a, b in product(NUMBERS, repeat=2):
        values = NUMBERS[a], NUMBERS[b]
        yield index_program(a + "_" + b, [spec(values)], [spec(values[::-1], CHUNK_KEYS, True)])
    yield index_program("file_only", f, [])
    yield index_program("chunk_only", [], c)
    yield index_program("reverse", [spec((1, 1), reversed(FILE_KEYS))],
                        [spec((1, 1), reversed(CHUNK_KEYS), True)])
    yield index_program("trailing", [secondary({**FILE_KEYS, "extra": 1}, "trailing")],
                        [secondary({**CHUNK_KEYS, "extra": 1}, "trailing", unique=True)])
    yield index_program("nonunique", f, [spec((1, 1), CHUNK_KEYS)])
    for label, value in (("one", 1), ("two", 2), ("oid", oid(80))):
        yield index_program("seed_" + label, f, c, existing=value)


def duplicate():
    """Failure while creating the unique chunk index must precede any user bytes."""
    owner = Bucket("grid_catalog_duplicate")
    rows = [{"_id": i, "files_id": oid(40), "n": 0, "data": Binary(b"z")} for i in (1, 2)]
    owner.calls.append(bulk_counts.command(SEED, "contract", {"insert": owner.chunks, "documents": rows}, ok(n=2)))
    owner.call("gridfs_bucket_open_upload_stream_with_id", "bucket", id=NEW.id,
               filename=NEW.filename, opts={"chunkSizeBytes": NEW.size})
    failed = "catalog_status"
    owner.call("stream_write", "catalog_error", owner.setup(), success=False, data=Binary(NEW.data), result={"count": Long(-1)})
    error = Contains({"server": True, "code": Long(11000), "message": Kind.NONEMPTY,
                      "streamSocket": False, "writeConcern": False})
    for operation in ("write", "close"):
        if operation == "close":
            owner.call("stream_close", failed, success=False, result={"status": 1})
        owner.call("gridfs_bucket_stream_error", failed, result={"hasError": True, "error": error})
    owner.call("stream_destroy", "bucket")
    owner.inspect(NEW, empty=True)
    files = [secondary(FILE_KEYS, "filename_1_uploadDate_1")]
    owner.calls.append(catalog(owner.files, files))
    owner.calls.append(catalog(owner.chunks, []))
    owner.call("collection_find_with_opts", "chunks", [{"find": owner.chunks, "filter": {}, "sort": {"_id": 1}}],
               collection=owner.chunks, filter={}, opts={"sort": {"_id": 1}}, result={"rows": rows})
    # Remove one specific conflicting row, then use a fresh stream on
    # the original bucket to check that the failed setup was not cached.
    delete = {"delete": owner.chunks, "deletes": [{"q": {"_id": 2}, "limit": 1}]}
    owner.calls.append(bulk_counts.command(SEED, "contract", delete, ok(n=1)))
    mark = len(owner.calls)
    owner.upload(NEW)
    write = owner.calls[mark + 1]
    probe, file_list, _, chunk_list, create = owner.setup()
    events = [event(cmd) for cmd in (probe, file_list, chunk_list, create)]
    owner.calls[mark + 1] = replace(write, rules=(PROBE, "client.grid_write", "client.monitor"),
                                    expect=replace(write.expect, fields={**write.expect.fields, "events": events}))
    owner.inspect(NEW)
    owner.download(NEW)
    owner.calls.append(catalog(owner.chunks, [secondary(CHUNK_KEYS, "files_id_1_n_1", unique=True)]))
    return owner.finish()


def queries():
    owner = Bucket("grid_catalog_search")
    docs = [File(oid(i), "archive", b"", 4, {"color": "blue" if i == 2 else "red"}).info(Millis(1000 + i))
            for i in range(1, 7)]
    load_files(owner, docs)
    selection = {"metadata.color": "red"}
    rows = [docs[i] for i in (5, 4, 3, 2, 0)]
    for allow in (None, True, False):
        opts = {"sort": {"uploadDate": -1}, "skip": 1, "limit": 3,
                "maxTimeMS": Long(30000), "noCursorTimeout": True}
        if allow is not None:
            opts["allowDiskUse"] = allow
        owner.call("gridfs_bucket_find", "search_files", [{"find": owner.files, "filter": selection, **opts}],
                   filter=selection, opts=opts, result={"rows": rows[1:4]})
        if allow is None:
            last = owner.calls[-1]
            first, = last.expect.fields["events"]
            absent = replace(first["command"], absent=("allowDiskUse",))
            expected = replace(last.expect, fields={**last.expect.fields, "events": [{**first, "command": absent}]})
            owner.calls[-1] = replace(last, expect=expected)
    opts = {"sort": {"uploadDate": -1}, "batchSize": 2}
    more = {"getMore": Kind.LIVE_CURSOR, "collection": owner.files, "batchSize": Long(2)}
    owner.call("gridfs_bucket_find", "search_files", [
        {"find": owner.files, "filter": selection, "sort": opts["sort"], "batchSize": Number(2, True)},
        more, more], filter=selection, opts=opts, result={"rows": rows})
    missing = {"metadata.unlisted": "red"}
    owner.call("gridfs_bucket_find", "search_files", [{"find": owner.files, "filter": missing}],
               filter=missing, result={"rows": []})
    return owner.finish()


def histories():
    return list(stable_client.ordinary([*indexes(), duplicate(), queries()]))
