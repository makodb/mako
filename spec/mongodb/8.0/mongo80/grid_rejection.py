"""Server write failures during uploads, distinct from a failing source stream."""

from dataclasses import dataclass, replace

from . import estimated, grid_copy, grid_partial, grid_removal, stable_client
from .client import ClientHistory, event
from .grid_client import chunk_delete, exact, record
from .gridfs import File, oid
from .terms import Binary, Bind, Contains, Kind, Long, Number, Ref, ok, require


SUITE = "grid-rejection"
PREFIX = "driver-grid_reject_"
CONTROL = File(oid(44), "control", b"preserve this file", 7, {})
ERROR = Contains({"server": True, "code": Long(121), "message": Kind.NONEMPTY,
                  "streamSocket": False, "writeConcern": False})


def failed(file, index):
    """None selects the file record, an ordinal selects a chunk."""
    parts = file.chunks()
    require(index is None or type(index) is int and 0 <= index < len(parts), "existing chunk or metadata")
    return len(parts) if index is None else index


def policy(owner, file, index, *, reset=False):
    table = owner.files if index is None else owner.chunks
    field, literal = ("filename", file.filename) if index is None else ("n", index)
    cmd = {"collMod": table, "validator": {} if reset else {field: {"$ne": literal}},
           "validationLevel": "strict", "validationAction": "error"}
    owner.call("collection_write_command_with_opts", "validator", [cmd], collection=table, command=cmd,
               result={"reply": ok()})


def attempts(owner, file, index):
    rows, commands = [], []
    parts = file.chunks()
    accepted = failed(file, index)
    for i, part in enumerate(parts[:accepted + 1]):
        ref = Ref(f"chunk{i}", Kind.OBJECT_ID)
        row = {"_id": Bind(ref.name, ref.kind, fresh=True), **part}
        commands.append({"insert": owner.chunks, "documents": [Contains(row)]})
        if i < accepted:
            rows.append({"_id": ref, **part})
    if index is None:
        commands.append({"insert": owner.files, "documents": [record(file)]})
    return commands, rows


def status(owner):
    owner.call("gridfs_bucket_stream_error", "server_status", result={"hasError": True, "error": ERROR})


def direct(owner, file, index, attempts, opts):
    owner.call("gridfs_bucket_open_upload_stream_with_id", "bucket",
               id=file.id, filename=file.filename, opts=opts)
    complete = len(file.data) // file.size
    during = index is not None and index < complete
    if file.data:
        owner.call("stream_write", "server_write", attempts[:complete], success=not during, data=Binary(file.data),
                   result={"count": Long(-1 if during else len(file.data))})
    if during:
        status(owner)
    owner.call("stream_close", "server_close", attempts[complete:], success=False, result={"status": 1})
    status(owner)
    owner.call("stream_write", "server_write", data=Binary(b"x"), success=False, result={"count": Long(-1)})
    status(owner)
    owner.call("stream_destroy", "bucket")


def copy(owner, file, commands):
    owner.open_file(data=file.data)
    opts = {"chunkSizeBytes": file.size, "metadata": file.metadata}
    owner.call("gridfs_bucket_upload_from_stream_with_id", "server_copy", commands,
               id=file.id, filename=file.filename, opts=opts, success=False, result={"error": ERROR},
               absent=("id",))
    owner.release(eof=True)


def program(length, index, *, caller):
    file = grid_partial.sample(length)
    require(not caller or index is None or index == length // file.size, "caller fails only at close")
    name = f"grid_reject_{'copy' if caller else 'direct'}_{length}_{index if index is not None else 'files'}"
    owner = grid_copy.Copy(name)
    owner.upload(CONTROL)
    commands, rows = attempts(owner, file, index)
    policy(owner, file, index)
    if caller:
        copy(owner, file, commands)
    else:
        direct(owner, file, index, commands, {"chunkSizeBytes": file.size, "metadata": file.metadata})

    owner.download(file, missing=True)
    selector = exact("files_id", file)
    opts = {"sort": {"n": 1}}
    find = {"find": owner.chunks, "filter": selector, **opts}
    owner.call("collection_find_with_opts", "orphans", [find], collection=owner.chunks,
               filter=selector, opts=opts, result={"rows": rows})
    owner.download(CONTROL)
    # Only the application decides to remove the orphans, after inspection.
    policy(owner, file, index, reset=True)
    owner.call("collection_delete_many", "orphan_cleanup", [chunk_delete(owner.chunks, file)],
               collection=owner.chunks, filter=selector, result={"reply": Contains({"deletedCount": Number(len(rows), True)})})
    owner.inspect(file, empty=True)
    owner.upload(file)
    owner.download(file)
    owner.download(CONTROL)
    return owner.finish()


def histories():
    closing = ((0, None), (256, None), (257, None), (1, 0), (257, 2))
    calls = [program(n, k, caller=c) for n, k in closing for c in (False, True)]
    calls.extend(program(513, k, caller=False) for k in (0, 1, 3))
    return tuple(stable_client.ordinary(calls))


# The public cases reject an extra deletion. The 2.6.1 programs require
# exactly one scoped abort after the same negative stream write.
APIS = ("mongoc_gridfs_bucket_new", "mongoc_stream_file_new", "mongoc_stream_file_get_fd",
        "mongoc_gridfs_bucket_upload_from_stream_with_id", "mongoc_stream_close", "mongoc_stream_destroy",
        "mongoc_gridfs_bucket_destroy")


@dataclass(frozen=True)
class Case:
    index: int
    release: bool = False

    def __post_init__(self):
        require(type(self.index) is int and self.index in (0, 1, 3, 4), "full or final partial chunk")
        require(type(self.release) is bool and (not self.release or self.index < 4), "copy loop failure")

    @property
    def name(self):
        return "peer_grid_reject_" + str(self.index) + ("_261" if self.release else "")

    @property
    def rules(self):
        if self.release:
            return ("client.grid_abort_261",)
        return ("client.grid_peer_close" if self.index == 4 else "client.grid_peer_write",)

    def hello(self):
        return estimated.Case(False).hello()

    def compile(self):
        file = grid_partial.sample(513)
        owner = grid_copy.Copy("peer_grid_reject_" + str(self.index))
        commands, _ = attempts(owner, file, self.index)
        if self.release:
            commands.append(chunk_delete(owner.chunks, file))
        owner.open_file(data=file.data)
        commands.insert(0, owner.setup()[0])
        opts = {"chunkSizeBytes": file.size, "metadata": file.metadata}
        owner.call("gridfs_bucket_upload_from_stream_with_id", "server_copy", commands,
                   id=file.id, filename=file.filename, opts=opts, success=False,
                   result={"error": ERROR}, absent=("id",))
        owner.release()
        plan = owner.finish()
        calls = []
        for call in plan.steps:
            values = dict(call.expect.fields)
            values["events"] = [event(e["command"].fields, ("lsid", "txnNumber")) for e in values["events"]]
            calls.append(replace(call, rules=self.rules, expect=Contains(values, call.expect.absent)))
        reply = {"ok": 1.0, "n": 0, "writeErrors": [
            {"index": 0, "code": 121, "errmsg": "Document failed validation"}]}
        replies = (grid_removal.batch(owner.files, [{"_id": 1}]),
                   *({"ok": 1.0, "n": 1} for _ in range(self.index)), reply)
        if self.release:
            replies += ({"ok": 1.0, "n": self.index},)
        return ClientHistory(self.name, tuple(calls)), replies


CASES = tuple(Case(i) for i in (0, 1, 3, 4))
CASES += tuple(Case(i, release=True) for i in (0, 1, 3))
