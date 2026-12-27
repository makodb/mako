"""GridFS I/O failures after data transfer, with caller-supplied streams."""

from dataclasses import dataclass, replace

from . import estimated, grid_removal, grid_retries, stable_client
from .client import Call, ClientHistory, ComparedCall, event
from .grid_client import Bucket, chunk_delete, exact, issue
from .gridfs import File, oid
from .terms import Binary, Contains, Long, require


SUITE = "grid-partial"
PREFIX = "driver-grid_partial_"
READ_LIMITS = (1, 128, 129, 513, 1025)
WRITE_LIMITS = (256, 512, 1024)
APIS = ("mongoc_gridfs_bucket_new", "mongoc_gridfs_bucket_download_to_stream", "mongoc_gridfs_bucket_destroy")


def sample(length):
    # Distinct blocks make a repeated or dropped 256-byte block observable.
    data = bytes((i + i // 256) % 256 for i in range(length))
    return File(oid(77), "partial.bin", data, 128, {"version": 1})


def queries(owner, file):
    return [{"find": owner.files, "filter": exact("_id", file)},
            {"find": owner.chunks, "filter": exact("files_id", file), "sort": {"n": 1}}]


def seen(data, *, error=False, short=False):
    result = {"count": Long(len(data)), "data": Binary(data), "closed": False,
              "destroyed": False, "ioError": error, "shortWrite": short}
    if error:
        result["error"] = issue("stream")
    return result


def programs():
    control = File(oid(88), "unrelated", b"control", 4, {})
    file = sample(1025)
    for length in READ_LIMITS:
        owner = Bucket(f"grid_partial_read_{length}")
        owner.upload(control)
        prefix = file.data[:length]
        # Full chunks have already reached the server. The buffered tail
        # is discarded by abort, never presented as a final short chunk.
        events = [owner.part(p) for p in file.chunks()[:length // file.size]]
        events.append(chunk_delete(owner.chunks, file))
        owner.call("gridfs_bucket_upload_from_stream_with_id", "prefix_read", events,
                   id=file.id, filename=file.filename, opts={"chunkSizeBytes": file.size, "metadata": file.metadata},
                   sourcePrefix=Binary(prefix), success=False, result=seen(prefix, error=True), absent=("id",))
        owner.inspect(file, empty=True)
        owner.download(control)
        owner.upload(file)
        owner.inspect(file)
        owner.download(file)
        yield owner.finish()
    for length in WRITE_LIMITS:
        owner = Bucket(f"grid_partial_write_{length}")
        owner.upload(file)
        owner.call("gridfs_bucket_download_to_stream", "prefix_write", queries(owner, file), id=file.id,
                   destinationLimit=length, success=False, result=seen(file.data[:length], error=True))
        owner.inspect(file)
        owner.download(file)
        yield owner.finish()


def histories():
    return tuple(stable_client.ordinary(programs()))


@dataclass(frozen=True)
class Case:
    length: int
    first: int
    release: bool = False

    def __post_init__(self):
        require(type(self.length) is int and type(self.first) is int and 0 < self.length <= 1025
                and 0 <= self.first < min(256, self.length), "positive short count or zero for control")
        require(type(self.release) is bool and (not self.release or self.first > 0), "actual short write")

    @property
    def name(self):
        return f"peer_grid_write_{self.length}_{self.first}" + ("_261" if self.release else "")

    @property
    def rules(self):
        if self.release:
            return ("client.grid_short_261",)
        return ("client.grid_short_write" if self.first else "client.grid_full_write",)

    def hello(self):
        return estimated.Case(False).hello()

    def compile(self):
        owner = Bucket(f"peer_grid_write_{self.length}_{self.first}")
        file = sample(self.length)
        records, chunks = grid_retries.documents(((file, 100),))
        events = [event(cmd, ("lsid", "txnNumber")) for cmd in queries(owner, file)]

        def local(request):
            return Call(self.rules, None, request, Contains({"success": True, "events": []}, ("error",)))

        # The 2.6.1 loop consumes 256 bytes per full read and advances
        # to the next read even when the destination accepted a prefix.
        data = file.data[:self.first] + file.data[256:] if self.release else file.data
        outcome = {**seen(data, short=bool(self.first)), "success": True, "events": events}
        transfer = {"api": APIS[1], "id": file.id, "firstWrite": self.first}
        plan = ClientHistory(self.name, (local(owner.calls[0].request),
                                         Call(self.rules, "find", transfer, Contains(outcome, ("error",))),
                                         local({"api": APIS[2]})))
        return plan, (grid_removal.batch(owner.files, records), grid_removal.batch(owner.chunks, chunks))


CASES = (Case(513, 0), Case(5, 2), Case(257, 255), Case(513, 1))
CASES += tuple(Case(c.length, c.first, release=True) for c in CASES if c.first)


# (file bytes, chunk size, accepted prefix before the selected write,
#  bytes accepted from that write). A zero count is the full-write control.
BLOCKS = ((5, 128, 0, 2), (255, 127, 0, 254), (256, 256, 0, 1),
          (257, 128, 0, 255), (513, 128, 0, 1), (513, 128, 256, 1),
          (777, 97, 256, 129), (777, 97, 512, 255), (777, 97, 768, 1),
          (1025, 511, 768, 127))


def live_block(length, chunk, offset, take):
    """Two obligations on a single download, then a separate read of the stored file."""
    require(all(type(n) is int for n in (length, chunk, offset, take))
            and 0 < length <= 1025 and 0 < chunk <= 512 and 0 <= offset < length
            and offset % 256 == 0 and 0 <= take < min(256, length - offset), "bounded block")
    owner = Bucket(f"grid_partial_blocks_{length}_{chunk}_{offset}_{take}")
    file = replace(sample(length), size=chunk)
    owner.upload(file)
    end = min(offset + 256, length)
    accepted = file.data if not take else file.data[:offset + take] + file.data[end:]
    result = seen(accepted, short=bool(take))
    owner.call("gridfs_bucket_download_to_stream", "copy_blocks", queries(owner, file),
               id=file.id, writeOffset=offset, writeCount=take,
               result={**result, "offered": Long(end - offset), "offset": Long(offset)})
    call = owner.calls[-1]
    public = Contains({"success": True, **seen(file.data, short=bool(take))}, ("error",))
    owner.calls[-1] = ComparedCall.alongside(call, "client.grid_entire_download", public)
    owner.inspect(file)
    owner.download(file)
    return owner.finish()


def block_histories():
    return tuple(stable_client.ordinary(
        live_block(length, chunk, offset, take)
        for length, chunk, offset, partial in BLOCKS for take in (0, partial)))
