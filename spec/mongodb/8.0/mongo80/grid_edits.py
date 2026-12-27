"""One random-access edit on a newly opened legacy file handle."""

from dataclasses import replace

from . import grid_files, gridfs, stable_client
from .grid_client import exact
from .terms import Binary, Bind, Kind, Long, Ref, require


SUITE = "grid-edits"
PREFIX = "driver-" + grid_files.PREFIX + "edit_"
# Initial length, write offset and gathered bytes. All pages are four bytes.
EDITS = {
    "interior": (8, 1, b"ab"),
    "overlap": (8, 3, b"abc"),
    "tail": (5, 4, b"abc"),
    "append": (8, 8, b"abcd"),
    "short_gap": (5, 6, b"x"),
    "boundary": (5, 8, b"abc"),
    "full_gap": (8, 12, b"abcd"),
    "several": (5, 13, b"abcdef"),
}


def write(file, offset, data):
    require(type(offset) is int and 0 <= offset < 256 and type(data) is bytes and data
            and offset + len(data) <= 256, "bounded, nonempty edit")
    end = offset + len(data)
    updated = file.data[:offset].ljust(offset, b"\0") + data + file.data[end:]
    return replace(file, data=updated)


def identities(bucket, file, existing=0):
    rows = []
    for part in file.chunks():
        index = part["n"]
        key = "chunk" + str(index)
        identity = Ref(key, Kind.OBJECT_ID) if index < existing else Bind(key, Kind.OBJECT_ID, fresh=True)
        rows.append({"_id": identity, **part})
    query = exact("files_id", file)
    opts = {"sort": {"n": 1}}
    command = {"find": bucket.chunks, "filter": query, **opts}
    bucket.call("collection_find_with_opts", "files_identity", [command], collection=bucket.chunks,
                filter=query, opts=opts, result={"rows": rows})


def updates(bucket, old, new, offset, end):
    """A clean file can flush a page without rewriting its metadata."""
    size = old.size
    first = min(offset, len(old.data)) // size
    last = (end - 1) // size
    pages = new.chunks()
    commands = []
    if first < len(old.chunks()):
        commands.append(bucket.read_chunks(old, first))
    for n in range(first, last):
        commands.append(bucket.page(new, pages[n]))
        # Extending with zeros dirties the file only after the entire
        # gap. The first subsequent flush persists that partial length.
        if offset > len(old.data) and n == (offset - 1) // size:
            commands.append(bucket.info(replace(new, data=new.data[:(n + 1) * size])))
    save = [bucket.page(new, pages[last]), bucket.info(new), bucket.info(new)]
    return commands, save


def edit(bucket, old, offset, data):
    new = write(old, offset, data)
    end = offset + len(data)
    bucket.lookup(old, True)
    gap = offset > len(old.data)
    if gap:
        bucket.seek("end", offset - len(old.data), offset)
        bucket.call("gridfs_file_readv", "files_gap", minimum=256,
                    result={"count": Long(0), "data": Binary(b"")})
        bucket.position(offset)
        bucket.get("length", Long(len(old.data)))
    else:
        bucket.seek("set", offset, offset)
    commands, save = updates(bucket, old, new, offset, end)
    buffers = [Binary(b) for b in (data[:1], data[1:]) if b]
    bucket.call("gridfs_file_writev", "files_edit", commands, also=("files_gap",) if gap else (),
                buffers=buffers, result={"count": Long(len(data))})
    bucket.position(end)
    bucket.get("length", Long(len(new.data)))
    bucket.call("gridfs_file_save", "files_save", save)
    bucket.release()
    return new


def program(label, initial):
    length, offset, data = EDITS[label]
    require(len(initial.data) == length and initial.size == 4, "selected four-byte-page input")
    old = replace(initial, metadata={"edition": 1})
    bucket = grid_files.Files("edit_" + label)
    bucket.create(old, False)
    bucket.save(old, False)
    identities(bucket, old)
    new = edit(bucket, old, offset, data)
    identities(bucket, new, len(old.chunks()))
    bucket.scan(new)
    bucket.lookup(new, True)
    bucket.get("id", old.id, "files_id")
    bucket.get("md5", old.legacy_digest)
    bucket.get("upload_date", grid_files.DATE)
    bucket.get("length", Long(len(new.data)))
    bucket.call("gridfs_file_readv", "files_edited", [bucket.read_chunks(new, 0)], minimum=256,
                result={"data": Binary(new.data), "count": Long(len(new.data))})
    bucket.position(len(new.data))
    bucket.call("gridfs_file_readv", "files_reopen", minimum=256,
                result={"data": Binary(b""), "count": Long(0)})
    bucket.release()
    return bucket.finish()


def histories(rows):
    source = {len(f.data): f for f in gridfs.examples(rows)}
    return tuple(stable_client.ordinary(program(label, source[shape[0]]) for label, shape in EDITS.items()))
