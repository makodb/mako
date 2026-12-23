"""GridFS byte layout and explicit, deprecated file checksum requests."""

from dataclasses import dataclass

from .client import simple_commands
from .placement import cursor
from .terms import Binary, History, Long, Millis, Number, ObjectId, Step, fail, ok, require


FILE_KEYS = {"filename": 1, "uploadDate": 1}
CHUNK_KEYS = {"files_id": 1, "n": 1}
WIRE = ("wire.frame", "wire.body")


def oid(n):
    return ObjectId(n.to_bytes(12, "big"))


@dataclass(frozen=True)
class File:
    id: ObjectId
    filename: str
    data: bytes
    size: int
    metadata: dict | None
    legacy_digest: str | None = None

    def chunks(self):
        require(type(self.size) is int and self.size > 0 and type(self.data) is bytes, "binary file and positive size")
        return [{"files_id": self.id, "n": i // self.size, "data": Binary(self.data[i:i + self.size])}
                for i in range(0, len(self.data), self.size)]

    def info(self, date):
        doc = {"_id": self.id, "length": Long(len(self.data)), "chunkSize": self.size,
               "uploadDate": date, "filename": self.filename}
        if self.metadata is not None:
            doc["metadata"] = self.metadata
        return doc


def examples(rows):
    return [File(oid(i), row["filename"], bytes.fromhex(row["data"]), row["size"],
                 row["metadata"], row["legacyDigest"]) for i, row in enumerate(rows, 1)]


def explicit(rows, database="grid_legacy", *, reopen=False):
    steps = []
    files = examples(rows)

    def step(rule, cmd, expected, **options):
        rules = (*WIRE, "grid." + rule)
        if reopen and rule == "insert":
            cmd = {**cmd, "writeConcern": {"w": 1, "j": True}}
            rules += ("write.ack", "storage.journal")
        steps.append(Step(rules, {**cmd, "$db": database}, expected, **options))

    # The two buckets deliberately reuse all parent identities with
    # different contents. Physical insertion order is opposite to n.
    roots = {"fs": files, "archive": [File(f.id, g.filename, g.data, g.size, g.metadata, g.legacy_digest)
                                      for f, g in zip(files, files[2:] + files[:2])]}
    for root, objects in roots.items():
        for suffix, index in (("files", {"key": FILE_KEYS, "name": "filename_1_uploadDate_1"}),
                              ("chunks", {"key": CHUNK_KEYS, "name": "files_id_1_n_1", "unique": True})):
            step("index", {"createIndexes": root + "." + suffix, "indexes": [index]},
                 ok(numIndexesBefore=Number(1, True), numIndexesAfter=Number(2, True)))
        parts = [p for f in objects for p in f.chunks()]
        chunks = [{"_id": oid(100 + i), **part} for i, part in enumerate(reversed(parts))]
        metadata = [f.info(Millis(1700000000000 + i)) for i, f in enumerate(objects)]
        for suffix, docs in (("chunks", chunks), ("files", metadata)):
            step("insert", {"insert": root + "." + suffix, "documents": docs}, ok(n=Number(len(docs), True)))

    for root, objects in roots.items():
        coll = root + ".chunks"
        for i, f in enumerate(objects):
            step("digest", {"filemd5": f.id, "root": root}, ok(md5=f.legacy_digest),
                 reopen_before=reopen and root == "fs" and i == 0)
            step("read", {"find": coll, "filter": {"files_id": f.id}, "sort": {"n": 1},
                          "projection": {"_id": 0}}, cursor(f.chunks(), database + "." + coll))
    return History(database, tuple(steps))


def invalid_chunks(rows):
    """Release test cases using the documented numeric alternative for files_id."""
    database = "grid_malformed"
    coll = "fs.chunks"
    steps = []
    example = next(f for f in examples(rows) if len(f.chunks()) == 1)
    good = {"_id": 1, "files_id": 1, "n": 0, "data": Binary(example.data)}
    missing = {"_id": 2, "files_id": 2, "n": 0}
    wrong = {"_id": 3, "files_id": 3, "n": 0, "data": 5}

    def command(rule, doc, result):
        steps.append(Step((*WIRE, "grid." + rule), {**doc, "$db": database}, result))

    def read(expected):
        command("int_chunks", {"find": coll, "filter": {}, "sort": {"_id": 1}},
                cursor(expected, database + "." + coll))

    lookup = {"filemd5": 1, "root": "fs"}
    command("int_chunks", {"insert": coll, "documents": [good]}, ok(n=Number(1, True)))
    command("no_index", lookup, fail(291))
    read([good])
    index = {"key": CHUNK_KEYS, "name": "files_id_1_n_1"}
    command("int_chunks", {"createIndexes": coll, "indexes": [index]},
            ok(numIndexesBefore=Number(1, True), numIndexesAfter=Number(2, True)))
    command("int_lookup", lookup, ok(md5=example.legacy_digest))
    command("bad_state", {**lookup, "partialOk": 1, "md5state": 5}, fail(50847))
    command("int_chunks", {"insert": coll, "documents": [missing, wrong]}, ok(n=Number(2, True)))
    command("bad_chunk", {**lookup, "filemd5": 2}, fail(50848))
    command("bad_chunk", {**lookup, "filemd5": 3}, fail(50849))
    read([good, missing, wrong])
    command("int_lookup", lookup, ok(md5=example.legacy_digest))
    return History(database, tuple(steps))


def legacy_client(rows):
    plan = explicit(rows, "grid_legacy_client")
    return simple_commands(plan.name, "client.grid_legacy", plan.steps)
