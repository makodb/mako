"""Relate upload completion to the file's timestamp, presence and BSON field widths."""

from dataclasses import replace

from . import grid_client, stable_client
from .client import ComparedCall
from .gridfs import File, oid
from .terms import Binary, Bind, Contains, Kind, Long, Ref, WallFloor, require, same_pattern


PREFIX = "driver-grid_clock_"
SUITE = "grid-clock"
TIME = "client.grid_close_clock"
SAVED = "client.grid_close_record"
ABSENT = "client.grid_metadata_absent"
EMPTY = "client.grid_metadata_261"
OPTION = "observeUploadClock"
OPEN = Ref("uploadOpened", Kind.WALL_TIME)
# Both binds validate a WallFloor, which also requires a BSON datetime.
START = Ref("closeStarted")
DATE = Ref("fileDate")
SIZES = (0, 1, 8, 11)
META = (None, {}, {"source": "contract", "extra": {"a": 1}})


def timed(step, file):
    fields = step.expect.fields
    if step.request["api"] == "mongoc_gridfs_bucket_open_upload_stream_with_id":
        fields = {**fields, "openedAt": Bind(OPEN.name, OPEN.kind)}
    else:
        require(step.request["api"] == "mongoc_stream_close", "clock bracket at close")
        events = list(fields["events"])
        final = events[-1]
        cmd = final["command"]
        require(final["name"] == "insert" and cmd.fields["insert"].endswith(".files"),
                "file publication is last")
        row = grid_client.record(file)
        dated = replace(row, fields={**row.fields, "uploadDate": Bind(DATE.name, WallFloor((START,)))})
        body = replace(cmd, fields={**cmd.fields, "documents": [dated]})
        events[-1] = {**final, "command": body}
        # Bind in chronological order, to the dates in this one C result.
        fields = {"closeStartedAt": Bind(START.name, WallFloor((OPEN,)), fresh=True),
                  **fields, "events": events, "closeFinishedAt": WallFloor((DATE,))}
    return replace(step, request={**step.request, OPTION: True}, rules=(*step.rules, TIME),
                   expect=replace(step.expect, fields=fields))


def program(size, ix):
    require(type(size) is int and size in SIZES and type(ix) is int and 0 <= ix < len(META), "clock fixture")
    b = grid_client.Bucket(f"grid_clock_{size}_{ix}")
    file = File(oid(1), "record.bin", bytes(range(size)), 8, META[ix])
    b.upload(file)
    for n, step in enumerate(b.calls):
        if step.request["api"] in ("mongoc_gridfs_bucket_open_upload_stream_with_id", "mongoc_stream_close"):
            b.calls[n] = timed(step, file)
    destroy = b.calls.pop()
    require(destroy.request["api"] == "mongoc_stream_destroy", "end of upload")
    b.call("stream_write", "close_write", data=Binary(b"x"), success=False, result={"count": Long(-1)})
    b.status("protocol")
    b.calls.append(destroy)
    # Re-read the date captured from the actual monitored insert, not
    # merely any date sampled inside the same interval.
    record = grid_client.record(file)
    identical = replace(record, fields={**record.fields, "uploadDate": DATE},
                        absent=(*record.absent, "contentType", "aliases"))
    b.call("gridfs_bucket_find", "close_record", [{"find": b.files, "filter": {}}],
           filter={}, result={"rows": [identical]})
    b.download(file)
    finished = b.finish()
    if file.metadata is None:
        # The separate omission test is last. Neither interpretation
        # consumes a time bound or changes another call's verdict.
        absent = ("contentType", "aliases", "md5")
        doc = file.info(Kind.WALL_TIME)
        omitted = Contains(doc, (*absent, "metadata"))
        extra = Contains({**doc, "metadata": {}}, absent)
        b.call("collection_find_with_opts", "metadata_absent", [{"find": b.files, "filter": {}}],
               collection=b.files, filter={}, result={"rows": [omitted]})
        step = b.calls[-1]
        other = replace(step.expect, fields={**step.expect.fields, "rows": [extra]})
        compared = ComparedCall.alongside(step, EMPTY, other)
        finished = replace(finished, steps=(*finished.steps, compared))
    return finished


def histories():
    return list(stable_client.ordinary(program(size, ix) for size in SIZES for ix in range(len(META))))


def registered(plan):
    return plan.name.startswith(PREFIX) and any(p.name == plan.name and same_pattern(p, plan) for p in histories())
