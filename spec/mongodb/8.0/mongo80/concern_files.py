"""GridFS cleanup and mapReduce output after a write concern failure."""

from dataclasses import replace

from . import concern_errors as failures, map_reduce
from .client import Client
from .grid_client import Bucket, chunk_delete, exact, record
from .gridfs import File, oid
from .terms import Binary, Bind, Code, Contains, IfPresent, Kind, Long, Millis, Number, Ref, ok, require


FIRST = File(oid(1), "filename", b"", 4, None)
GRID = "gridfs"
MAP = "mapReduce"
SEED = {**FIRST.info(Millis(0)), "length": 0}
INPUT = [{"_id": 1, "x": 11}, {"_id": 2, "x": 22}]
RULES = frozenset(("client.grid_wc_setup", "client.grid_wc_upload", "client.grid_wc_close",
                   "client.grid_wc_status", "client.grid_wc_abort", "client.grid_wc_delete",
                   "client.grid_wc_composed", "client.grid_wc_files", "client.concern_map"))


def grid_issue():
    error = failures.issue()
    return replace(error, fields={**error.fields, "code": Long(failures.ERROR["code"])})


def setup(bucket):
    command = {"insert": bucket.files, "documents": [SEED], "ordered": True}
    bucket.call("collection_insert_many", "wc_setup", [command], collection=bucket.files, documents=[SEED],
                result={"reply": Contains({"insertedCount": 1})})
    command = {"create": bucket.chunks}
    bucket.call("collection_write_command_with_opts", "wc_setup", [command], collection=bucket.chunks,
                command=command, result={"reply": ok()})


def upload(bucket, args, skip):
    require(args["source"] == {"$$hexBytes": "1122334455"} and set(args) == {"filename", "source"}
            and args["filename"] == FIRST.filename and skip in (0, 1), "one partial chunk")
    data = bytes.fromhex(args["source"]["$$hexBytes"])
    file = File(Ref("upload"), args["filename"], data, 261120, None)
    bucket.call("gridfs_bucket_open_upload_stream", "wc_upload", filename=file.filename,
                result={"id": Bind("upload", Kind.OBJECT_ID)})
    bucket.call("stream_write", "wc_upload", bucket.setup(), data=Binary(data), result={"count": Long(len(data))})
    bucket.status()
    chunk, = file.chunks()
    commands = [bucket.part(chunk)]
    remaining = [SEED]
    if skip:
        meta = record(file)
        commands.append({"insert": bucket.files, "documents": [replace(
            meta, fields={**meta.fields, "uploadDate": Bind("uploadedAt", Kind.WALL_TIME)})]})
        remaining.append(replace(meta, fields={**meta.fields, "uploadDate": Ref("uploadedAt")}))
    bucket.call("stream_close", "wc_close", commands, success=False, concernEvent=skip,
                injectConcern=dict(failures.ERROR), result={"status": 1, "beforeConcern": ok(n=Number(1, True))})
    step = bucket.calls.pop()
    bucket.calls.append(replace(step, rules=(*step.rules, failures.INJECT)))
    bucket.call("gridfs_bucket_stream_error", "wc_status", result={"hasError": True, "error": grid_issue()})
    bucket.call("gridfs_bucket_abort_upload", "wc_abort", [chunk_delete(bucket.chunks, file)])
    bucket.call("stream_destroy", "wc_abort")
    return remaining


def delete_or_rename(bucket, name, args):
    collection = bucket.files
    by_name = name.endswith("ByName")
    expected = {"filename": FIRST.filename} if by_name else {"id": {"$oid": FIRST.id.data.hex()}}
    rename = name in ("rename", "renameByName")
    if rename:
        expected["newFilename"] = "newfilename"
    require(args == expected, "one published file selection")
    selector = {"filename": FIRST.filename} if by_name else exact("_id", FIRST)
    if name == "delete":
        command = {"delete": collection, "deletes": [Contains({"q": selector, "limit": 1})]}
        bucket.call("gridfs_bucket_delete_by_id", "wc_delete", [command], id=FIRST.id, success=False,
                    result={"error": grid_issue()})
        remaining = []
    elif name == "deleteByName":
        query = {"find": collection, "filter": selector, "projection": {"_id": 1}}
        bucket.call("gridfs_bucket_find", "wc_composed", [query], filter=selector, opts={"projection": {"_id": 1}},
                    result={"rows": [{"_id": FIRST.id}]})
        ids = {"_id": {"$in": [FIRST.id]}}
        command = {"delete": collection, "deletes": [Contains({"q": ids, "limit": 0})]}
        bucket.call("collection_delete_many", "wc_composed", [command], collection=collection, filter=ids,
                    success=False, result={"error": failures.issue(),
                                           "reply": Contains({"deletedCount": 1, "writeConcernErrors": [failures.ERROR]})})
        remaining = []
    else:
        require(rename, "rename a single file or all revisions")
        change = {"$set": {"filename": args["newFilename"]}}
        statement = Contains({"q": selector, "u": change, "multi": True if by_name else IfPresent(False)})
        command = {"update": collection, "updates": [statement]}
        reply = {"matchedCount": 1, "modifiedCount": 1, "writeConcernErrors": [failures.ERROR]}
        bucket.call("collection_update_many" if by_name else "collection_update_one", "wc_composed", [command],
                    collection=collection, filter=selector, update=change,
                    success=False, result={"error": failures.issue(), "reply": Contains(reply)})
        remaining = [{**SEED, "filename": args["newFilename"]}]
    step = bucket.calls.pop()
    extra = {"nModified": Number(1, True)} if rename else {}
    original = ok(n=Number(1, True), **extra)
    bucket.calls.append(replace(step, rules=(*step.rules, failures.INJECT),
                                request={**step.request, "injectConcern": dict(failures.ERROR)},
                                expect=replace(step.expect, fields={**step.expect.fields, "beforeConcern": original})))
    return remaining


def grid(row):
    bucket = Bucket("ack_files_" + str(row["testIndex"]), default_chunk=True)
    setup(bucket)
    if row["operation"] == "upload":
        files = upload(bucket, row["arguments"], row["skip"])
    else:
        require(row["skip"] == 0, "only metadata insertion follows another write")
        files = delete_or_rename(bucket, row["operation"], row["arguments"])
    for collection, rows in ((bucket.files, files), (bucket.chunks, [])):
        order = {"length": 1, "_id": 1} if collection == bucket.files else {"_id": 1}
        query = {"find": collection, "filter": {}, "sort": order}
        bucket.call("collection_find_with_opts", "wc_files", [query], collection=collection, filter={},
                    opts={"sort": order}, result={"rows": rows})
    return bucket.finish()


def reduction(row):
    args = row["arguments"]
    require(row["operation"] == MAP and row["skip"] == 0 and
            args == {"map": {"$code": map_reduce.INCREMENT}, "reduce": {"$code": map_reduce.ADD},
                     "out": {"replace": "mapreduce_out"}}, "published replacement reduction")
    c = Client("ack_map")
    c.insert(INPUT, many=True)
    dest = Client(c.name + "_out")
    command = map_reduce.command(c.collection, {"replace": dest.collection}, Code(args["map"]["$code"]),
                                 Code(args["reduce"]["$code"]))
    output = map_reduce.totals(INPUT, command, set())
    c.call("write_command_with_opts", {"command": command}, ("client.concern_map",), [command])
    reply = Contains({"ok": Number(1), "result": dest.collection, "writeConcernError": failures.ERROR})
    c.calls[-1] = failures.inject(c.calls[-1], "client.concern_map", ok(result=dest.collection),
                                  success=False, error=failures.issue(), reply=reply)
    dest.find({}, sort={"_id": 1})
    read, = dest.calls
    rows = [map_reduce.document(k, v) for k, v in sorted(output.items())]
    c.calls.append(replace(read, expect=replace(read.expect, fields={**read.expect.fields, "rows": rows})))
    return c.finish()


def compile_program(row):
    require(set(row) == {"suite", "testIndex", "operation", "arguments", "command", "concern", "skip"}
            and row["suite"] in (GRID, MAP) and row["concern"] == failures.ERROR
            and type(row["skip"]) is int and type(row["testIndex"]) is int, "file error inputs")
    plan = grid(row) if row["suite"] == GRID else reduction(row)
    step, = (s for s in plan.steps if failures.INJECT in s.rules)
    require(step.command == row["command"], "injection command")
    return plan
