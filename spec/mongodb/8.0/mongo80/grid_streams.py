"""Borrowed GridFS streams. Separate persisted data from public status codes."""

from dataclasses import dataclass, replace

from . import estimated, grid_files, grid_rejection, grid_removal, grid_retries, gridfs, stable_client
from .client import Call, ClientHistory, ComparedCall, event
from .grid_client import Bucket, chunk_delete, exact
from .terms import Binary, Contains, Long, Number, require


SUITE = "grid-streams"
PREFIX = "driver-" + grid_files.PREFIX + "wrap_"


class Streams(grid_files.Files):
    def wrap(self, buffered):
        self.call("stream_gridfs_new", "files_wrap")
        if buffered:
            self.call("stream_buffered_new", "files_wrap", capacity=2)
        self.call("stream_get_base_stream", "files_wrap", result={"self": not buffered, "grid": True})
        for flag in ("check_closed", "timed_out", "should_retry"):
            self.call("stream_" + flag, "files_stream_state", result={"value": False})
        self.call("stream_poll", "files_stream_state", success=False, result={"count": Long(-1), "invalid": True})

    def exercise(self, file, buffered, failed):
        length = len(file.data)
        require(2 < length <= 2 * file.size, "two nonempty read buffers and at most two pages")
        self.create(file, False)
        self.wrap(buffered)
        self.call("stream_writev", "files_gather", self.initial_writes(file),
                  buffers=[Binary(file.data[:1]), Binary(file.data[1:])], result={"count": Long(length)})
        self.position(length)
        # Invoke the failure cleanup entry point explicitly on a dirty stream.
        # Neither path consumes the file. A second save must be local.
        dispose = "stream_failed" if failed else "stream_destroy"
        self.call(dispose, "files_dispose", self.initial_save(file))
        self.get("id", file.id, "files_id")
        self.position(length)
        self.call("gridfs_file_save", "files_save")
        self.release()
        self.scan(file)
        self.lookup(file, True)
        self.wrap(buffered)
        self.call("stream_readv", "files_scatter", [self.read_chunks(file, 0)], sizes=[2, length - 2],
                  result={"count": Long(length), "buffers": [Binary(file.data[:2]), Binary(file.data[2:])]})
        self.position(length)
        self.call("stream_destroy", "files_dispose")
        self.get("id", file.id, "files_id")
        self.release()
        return self.finish()


def save_status(owner, operation, commands, *, accepted):
    """Compare the public integer convention independently of the pinned implementation."""
    owner.call("stream_" + operation, "files_status_261", commands,
               success=not accepted, result={"status": int(accepted)})
    public = {"status": 0 if accepted else -1, "success": accepted}
    if not accepted:
        public["errnoSet"] = True
    owner.calls[-1] = ComparedCall.alongside(owner.calls[-1], "client.grid_files_status_api",
                                             Contains(public, ("error",)))


def save_history(file, operation, buffered, reject):
    require(operation in ("close", "flush") and type(buffered) is bool, "one stream status")
    require(reject in ("none", "page", "record") and
            len(file.data) == (5 if reject == "none" else 3) and file.size == 4, "bounded saved file")
    name = f"status_{operation}_{'buffered' if buffered else 'direct'}_{reject}"
    owner = Streams(name)
    file = replace(file, metadata={"status": name})
    accepted = reject == "none"
    target = 0 if reject == "page" else None
    if not accepted:
        grid_rejection.policy(owner, file, target)
    owner.create(file, False)
    owner.wrap(buffered)
    owner.call("stream_writev", "files_gather", owner.initial_writes(file),
               buffers=[Binary(file.data[:1]), Binary(file.data[1:])],
               result={"count": Long(len(file.data))})
    updates = owner.initial_save(file)
    # A page save performs a nested metadata save. Only successful
    # completion of both reaches the outer metadata update.
    end = {"page": 1, "record": 2, "none": 3}[reject]
    save_status(owner, operation, updates[:end], accepted=accepted)
    if not accepted:
        owner.call("gridfs_file_error", "files_validation",
                   result={"hasError": True, "error": grid_rejection.ERROR})
    owner.call("stream_destroy", "files_reclose", updates[:1] if reject == "page" else [])
    owner.get("id", file.id, "files_id")
    if accepted:
        owner.release()
        owner.scan(file)
        owner.lookup(file, True)
        owner.wrap(buffered)
        save_status(owner, operation, [], accepted=True)
        owner.call("stream_destroy", "files_reclose")
        owner.get("id", file.id, "files_id")
        owner.release()
        owner.scan(file)
    else:
        owner.call("gridfs_file_destroy", "files_owner")
        owner.scan(file if reject == "record" else None, unlinked=True)
        grid_rejection.policy(owner, file, target, reset=True)
        owner.call("collection_delete_many", "orphan_cleanup", [chunk_delete(owner.chunks, file)],
                   collection=owner.chunks, filter=exact("files_id", file),
                   result={"reply": Contains({"deletedCount": Number(int(reject == "record"), True)})})
        owner.scan()
    return owner.finish()


def saves(rows):
    files = {len(f.data): f for f in gridfs.examples(rows)}
    return tuple(stable_client.ordinary(
        save_history(files[5 if outcome == "none" else 3], operation, buffered, outcome)
        for operation in ("close", "flush") for buffered in (False, True)
        for outcome in ("none", "page", "record")))


def histories(rows):
    files = {len(f.data): f for f in gridfs.examples(rows)}
    plans = []
    for length in (3, 5):
        for wrapper in ("direct", "buffered"):
            for release in ("destroy", "failed"):
                key = f"{length}_{wrapper}_{release}"
                file = replace(files[length], metadata={"variant": key})
                plans.append(Streams("wrap_" + key).exercise(file, wrapper == "buffered", release == "failed"))
    return tuple(stable_client.ordinary(plans))


APIS = ("mongoc_client_get_gridfs", "mongoc_gridfs_find_one_by_filename", "mongoc_stream_gridfs_new",
        "mongoc_stream_flush", "mongoc_stream_close", "mongoc_stream_destroy", "mongoc_gridfs_file_get_id",
        "mongoc_gridfs_file_destroy", "mongoc_gridfs_destroy")


@dataclass(frozen=True)
class Case:
    operation: str
    release: bool = False

    def __post_init__(self):
        require(self.operation in ("flush", "close"), "one GridFS status")

    @property
    def name(self):
        return "peer_grid_status_" + self.operation + ("_261" if self.release else "")

    @property
    def rules(self):
        return ("client.grid_status_" + self.operation + ("_261" if self.release else ""),)

    def hello(self):
        return estimated.Case(False).hello()

    def compile(self):
        prefix = "peer_grid_status_" + self.operation
        owner = Bucket(prefix)
        _, files, make_files, chunks, make_chunks = owner.setup()
        file = grid_retries.FIRST
        records, _ = grid_retries.documents(grid_retries.FILES[:1])
        find = {"find": owner.files, "filter": {"filename": file.filename}, "limit": 1}

        def call(api, commands=(), result=None, **args):
            events = [event(cmd, ("lsid", "txnNumber")) for cmd in commands]
            fields = result or {}
            # The adapter exposes the integer and derives a separate
            # public zero-status indicator for these two operations.
            expected = Contains({**fields, "success": fields.get("status", 0) == 0, "events": events}, ("error",))
            return Call(self.rules, events[0]["name"] if events else None, {"api": "mongoc_" + api, **args}, expected)

        plan = ClientHistory(self.name, (
            call("client_get_gridfs", [chunks, make_chunks, files, make_files], prefix=prefix),
            call("gridfs_find_one_by_filename", [find], filename=file.filename),
            call("stream_gridfs_new"),
            call("stream_" + self.operation, result={"status": int(self.release)}),
            call("stream_destroy"),
            call("gridfs_file_get_id", result={"id": file.id}),
            call("gridfs_file_destroy"),
            call("gridfs_destroy")))
        batch = grid_removal.batch
        replies = (batch(owner.chunks, []), {"ok": 1.0}, batch(owner.files, []), {"ok": 1.0},
                   batch(owner.files, records))
        return plan, replies


CASES = tuple(Case(op, release) for release in (False, True) for op in ("flush", "close"))
