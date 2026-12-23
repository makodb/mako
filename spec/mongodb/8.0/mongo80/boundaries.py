"""Capacity postconditions using bounded operations and small result sets."""

from dataclasses import dataclass, replace

from .model import Model
from .placement import cursor
from .terms import Contains, History, Kind, Number, RepeatedText, SourceReview, Step, fail, ok, require


LIMIT = 16 * 1024 * 1024
BATCH = 100_000
DB = "capacity"
WIRE = ("wire.body", "wire.frame")
RESERVED = 20
DEFAULT_DEPTH = 200
DEPTH_CONTROLS = {"depth-minimum": 21, "depth-hundred": 120}


def stored_depth(root):
    """Count nonempty objects and arrays along the deepest path, including the document root."""
    require(type(root) is dict, "root of a stored document")
    pending, result = [(root, 0)], 0
    while pending:
        current, n = pending.pop()
        if type(current) not in (dict, list) or not current:
            continue
        result = max(result, n + 1)
        pending.extend((v, n + 1) for v in (current.values() if type(current) is dict else current))
    return result


def max_depth(profile):
    expected = DEFAULT_DEPTH if profile == "standalone" else DEPTH_CONTROLS[profile]
    return Step((*WIRE, "capacity.setting"), {"getParameter": 1, "maxBSONDepth": 1, "$db": "admin"},
                ok(maxBSONDepth=Number(expected, True)))


def depth_error(index):
    return Contains({"index": Number(index, True), "code": Number(15, True), "errmsg": Kind.NONEMPTY})


def limited_update(collection, spec, accepted):
    base = modify("depth_storage", collection, spec, allowed=accepted)
    if accepted:
        return base
    return replace(base, expect=Contains({"ok": Number(1), "n": Number(0, True),
        "nModified": Number(0, True), "writeErrors": [depth_error(0)]}, ("writeConcernError", "upserted")))


def ordered_insert(name, rows, accepted):
    outcome = ok(n=Number(len(rows), True)) if accepted else Contains(
        {"ok": Number(1), "n": Number(1, True), "writeErrors": [depth_error(1)]}, ("writeConcernError",))
    return command("depth_storage", {"insert": name, "ordered": True, "documents": rows}, outcome,
                   sequence="documents")


def read_depth(name, rows):
    return command("depth_storage", {"find": name, "sort": {"_id": 1}}, cursor(rows, DB + "." + name))


def compared(step, rule, original):
    return replace(step, review=SourceReview("capacity." + rule, original.expect))


def command(rule, body, result, *, sequence=None):
    rules = (*WIRE, "capacity." + rule) + (("wire.sequence",) if sequence else ())
    return Step(rules, {**body, "$db": DB}, result, sequence=sequence)


def insert(rule, row, *, collection=None):
    return command(rule, {"insert": collection or rule, "documents": [row]}, ok(n=Number(1, True)),
                   sequence="documents")


def modify(rule, collection, spec, *, allowed):
    op = {"q": {"_id": 1}, "u": spec}
    result = ok(n=Number(1, True), nModified=Number(1, True))
    if not allowed:
        error = Contains({"index": Number(0, True), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY})
        result = Contains({"ok": Number(1), "nModified": Number(0, True), "writeErrors": [error]},
                          ("writeConcernError", "upserted"))
    return command(rule, {"update": collection, "updates": [op]}, result)


def change(rule, fields, *, allowed, collection=None):
    return modify(rule, collection or rule, {"$set": fields}, allowed=allowed)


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


def depth(mixed, extra=1, *, limit=None):
    require(type(extra) is int and extra in (1, 2), "bounded depth increase")
    label = ("array" if mixed else "object") + ("_over" if extra == 2 else "")
    levels = 100 if limit is None else limit
    require(type(levels) is int and levels in (100, DEFAULT_DEPTH - RESERVED), "registered depths")
    require(limit is None or extra == 1, "one excess level at the storage boundary")
    collection = "depth_" + label + ("" if limit is None else "_" + str(limit))

    # Derive the path independently of the values stored at its leaf.
    path = ".".join(["v"] + ["0" if mixed and i % 2 == 1 else "v" for i in reversed(range(levels - 1))])
    row = embedded(mixed, levels - 1, 1)

    def read(expected):
        if limit is not None:
            return read_depth(collection, [expected])
        return command("depth", {"find": collection, "sort": {"_id": 1}},
                       cursor([expected], DB + "." + collection))

    changed = embedded(mixed, levels - 1, 2)
    key = "depth" if limit is None else "depth_storage"
    seed = insert(key, row, collection=collection)
    update = change(key, {path: 2}, allowed=True, collection=collection)
    rule, value = ("depth_root", {"extra": 1}) if extra == 1 else ("depth_excess", {"extra": {"v": 1}})
    expanded = embedded(mixed, levels - 1, value)
    require(stored_depth(changed) == levels and stored_depth(expanded) == levels + extra, "dotted update levels")
    profile = "depth-hundred" if limit == 100 else "standalone"
    after = limited_update(collection, {"$set": {path: value}}, limit is None)
    last = read_depth(collection, [changed if limit is not None else expanded])
    if limit is None:
        after = compared(after, rule, change(rule, {path: value}, allowed=False, collection=collection))
        last = compared(last, rule, read(changed))
    before = (max_depth(profile),) if limit is not None else ()
    return History("capacity_" + collection, (*before, seed, read(row), update, read(changed), after, last), profile)


def insert_depth(mixed, *, empty=False):
    name = "depth_insert_" + ("array" if mixed else "object") + ("_empty" if empty else "")
    if empty:
        leaf = [] if mixed else {}
        prefix = {**embedded(mixed, 98, leaf), "_id": 0}
        excessive = embedded(mixed, 99, leaf)
        rule = "depth_root"
    else:
        prefix, excessive, rule = {"_id": 0}, embedded(mixed, 101, 1), "depth_excess"
    rows = [prefix, excessive, {"_id": 2}]
    error = Contains({"index": Number(1, True), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY})
    result = Contains({"ok": Number(1), "n": Number(1, True), "writeErrors": [error]}, ("writeConcernError",))
    write = compared(ordered_insert(name, rows, True), rule,
                     command(rule, {"insert": name, "ordered": True, "documents": rows}, result, sequence="documents"))
    read = compared(read_depth(name, rows), rule, read_depth(name, [prefix]))
    return History("capacity_" + name, (write, read))


def insert_limit(mixed, profile, empty):
    bound = DEFAULT_DEPTH if profile == "standalone" else DEPTH_CONTROLS[profile]
    limit = bound - RESERVED
    tag = ("array" if mixed else "object") + ("_empty" if empty else "")
    name = f"depth_{tag}_ordered_{limit}"
    leaf = ([] if mixed else {}) if empty else 1
    prefix = {**embedded(mixed, limit - 1, leaf), "_id": 0}
    rows = [prefix, embedded(mixed, limit, leaf), {"_id": 2}]
    require([stored_depth(r) for r in rows] == [limit, limit + 1, 1], "storage boundary")
    return History("capacity_" + name, (max_depth(profile), ordered_insert(name, rows, False),
                                         read_depth(name, [prefix])), profile)


def replacement_depth(pipeline, *, limit=None):
    require(limit is None or type(limit) is int and limit in (100, DEFAULT_DEPTH - RESERVED), "registered depths")
    name = "depth_" + ("pipeline" if pipeline else "replacement") + ("" if limit is None else "_" + str(limit))
    seed = insert("depth", {"_id": 1}, collection=name)
    current = embedded(True, (limit or 100) - 1, 2)
    next_row = embedded(True, limit or 101, 3)
    read = read_depth(name, [current])

    def spec(row):
        return [{"$replaceWith": {"$literal": row}}] if pipeline else row

    profile = "depth-hundred" if limit == 100 else "standalone"
    after = limited_update(name, spec(next_row), limit is None)
    last = read
    if limit is None:
        after = compared(after, "depth_excess", modify("depth_excess", name, spec(next_row), allowed=False))
        last = compared(read_depth(name, [next_row]), "depth_excess", read)
    before = (max_depth(profile),) if limit is not None else ()
    return History("capacity_" + name, (*before, seed, limited_update(name, spec(current), True), read, after, last),
                   profile)


def depth_controls():
    for mixed in (False, True):
        for profile in ("standalone", *DEPTH_CONTROLS):
            for empty in (False, True):
                yield insert_limit(mixed, profile, empty)
        for bound in (100, DEFAULT_DEPTH - RESERVED):
            yield depth(mixed, limit=bound)
            yield replacement_depth(mixed, limit=bound)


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
            insert_depth(False), insert_depth(True), insert_depth(False, empty=True),
            insert_depth(True, empty=True), replacement_depth(False), replacement_depth(True),
            batch(BATCH), batch(BATCH + 1), *depth_controls()]
