"""GridFS numeric metadata on existing files, with normalized downloads as controls."""

from dataclasses import replace
from itertools import product

from . import bulk_counts, decimal128, stable_client
from .client import ComparedCall
from .grid_client import Bucket, exact, issue
from .gridfs import File, oid
from .terms import Contains, Long, Millis, Number, ok, require


SUITE = "grid-numbers"
PREPARE = "client.grid_numeric_prepare"
WIDTHS = ("int", "long", "double", "decimal")
PAYLOAD = b"\x00A\xffB\x00CD"


def number(value, width):
    require(type(value) is int and 0 <= value <= len(PAYLOAD) and width in WIDTHS, "exact GridFS number")
    if width == "long":
        return Long(value)
    if width == "double":
        return float(value)
    if width == "decimal":
        return decimal128.parse(str(value))
    return value


def snapshot(owner, file, info, chunks):
    query = exact("_id", file)
    owner.call("gridfs_bucket_find", "numeric_check", [{"find": owner.files, "filter": query}],
               filter=query, result={"rows": [info]})
    command = {"find": owner.chunks, "filter": exact("files_id", file), "sort": {"n": 1}}
    reply = ok(cursor=Contains({"ns": "contract." + owner.chunks, "id": Long(0), "firstBatch": chunks}))
    owner.calls.append(bulk_counts.command("client.grid_numeric_check", "contract", command, reply))


def download(owner, file, length, size):
    """Keep the public GridFS interpretation at the first point of disagreement."""
    if size != "int":
        find = {"find": owner.files, "filter": exact("_id", file)}
        owner.call("gridfs_bucket_open_download_stream", "size_reader", [find], id=file.id,
                   success=False, result={"error": issue("corrupt")})
        opened = owner.calls[-1]
        alternative = Contains({"success": True, "events": opened.expect.fields["events"]}, ("error",))
        owner.calls[-1] = ComparedCall.alongside(opened, "client.grid_other_size", alternative)
        return

    start = len(owner.calls)
    if length == "decimal" and file.data:
        # The public read requires a find on chunks and file bytes. In libbson
        # 2.6.1 the length accessor maps Decimal128 to zero before this read.
        expected = Bucket(owner.name)
        expected.download(file)
        positive = expected.calls[2]
        owner.download(replace(file, data=b""))
        pos = start + 1
        read = owner.calls[pos]
        require(read.request == positive.request and read.request["api"] == "mongoc_stream_read",
                "identical first read")
        read = replace(read, rules=(*read.rules, "client.grid_length_reader"))
        owner.calls[pos] = ComparedCall.alongside(read, "client.grid_other_length", positive.expect)
    else:
        owner.download(file)
        opened = owner.calls[start]
        owner.calls[start] = replace(opened, rules=(*opened.rules, "client.grid_numeric_open"))


def program(n, length, size):
    require(n in (0, 6, 7), "empty, exact or partial final chunk")
    file = File(oid(1), "legacy.bin", PAYLOAD[:n], 3, {"private": False})
    owner = Bucket(f"grid_numbers_{n}_{length}_{size}")
    standard = {**file.info(Millis(123)), "application": {"tag": "retained"}}
    info = {**standard, "length": number(n, length), "chunkSize": number(3, size)}
    chunks = [{"_id": oid(i), **item} for i, item in enumerate(file.chunks(), 2)]
    for table, docs in ((owner.files, [info]), (owner.chunks, chunks)):
        if docs:
            command = {"insert": table, "documents": docs}
            owner.calls.append(bulk_counts.command(PREPARE, "contract", command, ok(n=len(docs))))
    snapshot(owner, file, info, chunks)
    download(owner, file, length, size)
    snapshot(owner, file, info, chunks)
    if (length, size) != ("long", "int"):
        # Change only the two numeric representations in the same stored file.
        patch = {"length": standard["length"], "chunkSize": standard["chunkSize"]}
        update = {"q": exact("_id", file), "u": {"$set": patch}}
        owner.calls.append(bulk_counts.command(PREPARE, "contract", {"update": owner.files, "updates": [update]},
                                               ok(n=Number(1, True), nModified=Number(1, True))))
        owner.download(file)
        snapshot(owner, file, standard, chunks)
    return owner.finish()


def histories():
    return list(stable_client.ordinary(program(*args) for args in product((0, 6, 7), WIDTHS, WIDTHS)))
