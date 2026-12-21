"""Capacity postconditions using bounded operations and small result sets."""

from dataclasses import dataclass

from .model import Model
from .placement import cursor
from .terms import Contains, History, Kind, Number, RepeatedText, Step, fail, ok, require


LIMIT = 16 * 1024 * 1024
BATCH = 100_000
DB = "capacity"
WIRE = ("wire.body", "wire.frame")


def command(rule, body, result, *, sequence=None):
    rules = (*WIRE, "capacity." + rule) + (("wire.sequence",) if sequence else ())
    return Step(rules, {**body, "$db": DB}, result, sequence=sequence)


def insert(rule, row, *, collection=None):
    return command(rule, {"insert": collection or rule, "documents": [row]}, ok(n=Number(1, True)),
                   sequence="documents")


def change(rule, fields, *, allowed, collection=None):
    op = {"q": {"_id": 1}, "u": {"$set": fields}}
    result = ok(n=Number(1, True), nModified=Number(1, True))
    if not allowed:
        error = Contains({"index": Number(0, True), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY})
        result = Contains({"ok": Number(1), "nModified": Number(0, True), "writeErrors": [error]},
                          ("writeConcernError", "upserted"))
    return command(rule, {"update": collection or rule, "updates": [op]}, result)


def document():
    # 5 empty-document bytes, 9 for _id, 7 for n and 8 bytes of UTF-8
    # element overhead for v, including both terminating zeroes.
    row = {"_id": 1, "n": 1, "v": RepeatedText("x", LIMIT - (5 + 9 + 7 + 8))}

    def size(n):
        body = {"aggregate": "document", "pipeline": [{"$project": {"n": 1, "bytes": {"$bsonSize": "$$ROOT"}}}],
                "cursor": {}}
        return command("document", body, cursor([{"_id": 1, "n": n, "bytes": Number(LIMIT, True)}],
                                                DB + ".document"))

    # An int32 payload uses four bytes. The empty string uses five.
    return History("capacity_bson_bytes", (insert("document", row), size(1),
                                            change("document", {"n": 2}, allowed=True), size(2),
                                            change("document", {"n": ""}, allowed=False), size(2)))


def embedded(mixed, count, value):
    for level in range(count):
        value = [value] if mixed and level % 2 == 1 else {"v": value}
    return {"_id": 1, "v": value}


def depth(mixed, extra=1):
    require(type(extra) is int and extra in (1, 2), "bounded depth increase")
    label = ("array" if mixed else "object") + ("_over" if extra == 2 else "")
    collection = "depth_" + label

    # Derive the path independently of the values stored at its leaf.
    path = ".".join(["v"] + ["0" if mixed and i % 2 == 1 else "v" for i in reversed(range(99))])
    row = embedded(mixed, 99, 1)

    def read(expected):
        return command("depth", {"find": collection, "sort": {"_id": 1}},
                       cursor([expected], DB + "." + collection))

    changed = embedded(mixed, 99, 2)
    seed = insert("depth", row, collection=collection)
    update = change("depth", {path: 2}, allowed=True, collection=collection)
    rule, value = ("depth_root", {"extra": 1}) if extra == 1 else ("depth_excess", {"extra": {"v": 1}})
    overflow = change(rule, {path: value}, allowed=False, collection=collection)
    return History("capacity_depth_" + label, (seed, read(row), update, read(changed), overflow, read(changed)))


def insert_depth(mixed):
    name = "depth_insert_" + ("array" if mixed else "object")
    prefix = {"_id": 0}
    rows = [prefix, embedded(mixed, 101, 1), {"_id": 2}]
    error = Contains({"index": Number(1, True), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY})
    result = Contains({"ok": Number(1), "n": Number(1, True), "writeErrors": [error]}, ("writeConcernError",))
    write = command("depth_excess", {"insert": name, "ordered": True, "documents": rows}, result,
                    sequence="documents")
    read = command("depth_excess", {"find": name, "sort": {"_id": 1}}, cursor([prefix], DB + "." + name))
    return History("capacity_" + name, (write, read))


@dataclass(frozen=True)
class Batch(Step):
    """The sequence prefix is followed by copies of its last document."""
    count: int = BATCH

    def __post_init__(self):
        require(type(self.count) is int and self.count in (BATCH, BATCH + 1)
                and self.sequence == "documents" and self.command == "insert"
                and self.request.get("documents") == [{"_id": 1}, {"_id": 1}, {"_id": 2}]
                and self.request.get("ordered") is True, "bounded ordered insert sequence")


def batch(count):
    name = "batch_" + str(count)
    model = Model("capacity_" + name, name, DB)
    request = {"insert": name, "documents": [{"_id": 1}, {"_id": 1}, {"_id": 2}], "ordered": True}
    model.issue(request, sequence="documents")
    prefix = model.steps[0]
    allowed = count == BATCH
    rules = prefix.rules if allowed else (*WIRE, "wire.sequence")
    first = Batch((*rules, "wire.batch_size", "capacity.batch"), prefix.request,
                  prefix.expect if allowed else fail(), sequence="documents", count=count)
    rows = [{"_id": 1}] if allowed else []
    read = command("batch", {"find": name, "sort": {"_id": 1}}, cursor(rows, DB + "." + name))
    return History(model.name, (first, read))


def histories():
    return [document(), depth(False), depth(True), depth(False, 2), depth(True, 2),
            insert_depth(False), insert_depth(True), batch(BATCH), batch(BATCH + 1)]
