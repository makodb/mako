"""GridFS queries use literal equality for every user-supplied file id."""

from dataclasses import dataclass, replace

from .grid_client import Bucket
from .gridfs import File, oid
from .terms import BsonLimit, Contains, IfPresent, Millis, require


FIRST = File(oid(1), "file-1", b"\x11\x22", 4, None)
SECOND = File(oid(2), "file-2", b"", 4, None)
LITERAL = {"$gt": BsonLimit.MIN_KEY}


def documents():
    # Preserve the published integer widths in the pre-existing records.
    files = [{**f.info(Millis(0)), "length": len(f.data)} for f in (FIRST, SECOND)]
    chunks = [{"_id": oid(0x11), **item} for item in FIRST.chunks()]
    return files, chunks


@dataclass(frozen=True)
class Absent:
    id: dict


@dataclass(frozen=True)
class Case:
    operation: str
    missing: bool = False
    filename: str | None = None

    def compile(self):
        require((self.operation == "rename") == bool(self.filename), "filename only on rename")
        bucket = Bucket("grid_eq_" + self.operation + ("_missing" if self.missing else ""), default_chunk=True)
        files, chunks = documents()
        for collection, rows in ((bucket.files, files), (bucket.chunks, chunks)):
            command = {"insert": collection, "documents": rows, "ordered": True}
            bucket.call("collection_insert_many", "eq_setup", [command], collection=collection, documents=rows,
                        result={"reply": Contains({"insertedCount": len(rows)})})
        target = Absent(LITERAL) if self.missing else FIRST
        found = [f for f in files if f["_id"] == target.id]
        require(len(found) == int(not self.missing), "one literal match or no file")
        start = len(bucket.calls)
        if self.operation == "rename":
            selector = {"_id": {"$eq": target.id}}
            update = {"$set": {"filename": self.filename}}
            statement = Contains({"q": selector, "u": update, "multi": IfPresent(False), "upsert": IfPresent(False)})
            cmd = {"update": bucket.files, "updates": [statement]}
            reply = Contains({"matchedCount": len(found), "modifiedCount": len(found)}, ("upsertedId",))
            bucket.call("collection_update_one", "eq_rename", [cmd], collection=bucket.files, filter=selector,
                        update=update, result={"reply": reply})
            files = [{**row, "filename": self.filename} if row in found else row for row in files]
        elif self.operation == "download":
            bucket.download(target, missing=self.missing)
        elif self.operation == "delete":
            bucket.delete(target, missing=self.missing)
            files = [row for row in files if row not in found]
            chunks = [row for row in chunks if row["files_id"] != target.id]
        else:
            require(False, "unknown GridFS operation")
        for i in range(start, len(bucket.calls)):
            call = bucket.calls[i]
            if call.command in ("find", "delete"):
                bucket.calls[i] = replace(call, rules=(*call.rules, "client.grid_eq_id"))
        for collection, rows in ((bucket.files, files), (bucket.chunks, chunks)):
            command = {"find": collection, "filter": {}, "sort": {"_id": 1}}
            bucket.call("collection_find_with_opts", "eq_outcome", [command], collection=collection, filter={},
                        opts={"sort": {"_id": 1}}, result={"rows": rows})
        return bucket.finish()


CASES = (Case("download"), Case("delete"), Case("rename", filename="file-1-renamed"),
         Case("delete", True), Case("download", True), Case("rename", True, "injected"))


def histories():
    return [c.compile() for c in CASES]
