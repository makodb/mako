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


def depth(mixed):
    label = "array" if mixed else "object"
    collection = "depth_" + label
    def embedded(value):
        for level in range(99):
            value = [value] if mixed and level % 2 == 1 else {"v": value}
        return {"_id": 1, "v": value}

    # Derive the path independently of the values stored at its leaf.
    path = ".".join(["v"] + ["0" if mixed and i % 2 == 1 else "v" for i in reversed(range(99))])
    row = embedded(1)

    def read(expected):
        return command("depth", {"find": collection, "sort": {"_id": 1}},
                       cursor([expected], DB + "." + collection))

    # Change the leaf's scalar value and then try to replace it with
    # an embedded document. Only the latter increases the nesting depth.
    def update(v, allowed):
        return change("depth", {path: v}, allowed=allowed, collection=collection)

    changed = embedded(2)
    seed = insert("depth", row, collection=collection)
    return History("capacity_depth_" + label, (seed, read(row), update(2, True), read(changed),
                                               update({"extra": 1}, False), read(changed)))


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
    return [document(), depth(False), depth(True), batch(BATCH), batch(BATCH + 1)]
