"""Move a populated namespace and preserve the declared identity invariants."""

from dataclasses import replace

from .client import Call, Client
from .locks import admin
from .measurements import META, Series, duplicate_rows
from .terms import Bag, Bind, Contains, History, Kind, Long, Number, Ref, Step, fail, ok, require

WC = {"w": 1}
ROWS = [{"_id": 1, "price": 10}, {"_id": 2, "price": 7}]
OTHER = [{"_id": 3, "price": 1}]
SECONDARY = {"key": {"price": 1}, "name": "by_price"}


def wire(db, command, expected, *rules, restart=False):
    return Step(("wire.body", "wire.frame", *rules), {**command, "$db": db}, expected, reopen_before=restart)


def reply(ns, rows):
    return ok(cursor=Contains({"id": Long(0), "ns": ns, "firstBatch": rows}))


def listing(ns, identity=None):
    db, name = ns.split(".", 1)
    rows = []
    if identity:
        rows.append(Contains({"name": name, "type": "collection", "info": Contains({"uuid": identity})}))
    return wire(db, {"listCollections": 1, "filter": {"name": name}},
                reply(db + ".$cmd.listCollections", rows), "rename.names")


def seed(ns, rows):
    db, name = ns.split(".", 1)
    return wire(db, {"insert": name, "documents": rows}, ok(n=Number(len(rows), True)), "insert.batch")


def read(ns, rows, restart=False):
    db, name = ns.split(".", 1)
    extra = ("storage.recover",) if restart else ()
    return wire(db, {"find": name, "sort": {"_id": 1}}, reply(ns, rows),
                "rename.contents", *extra, restart=restart)


def same(case, *, occupied=False, restart=False, cursor=False):
    db = "catalog_rename_" + case
    old, new = db + ".old", db + ".sold"
    steps = [
        seed(old, ROWS),
        wire(db, {"createIndexes": "old", "indexes": [SECONDARY]},
             ok(numIndexesBefore=Number(1, True), numIndexesAfter=Number(2, True)), "catalog.build"),
        listing(old, Bind("original", Kind.UUID)),
    ]
    cmd = {"renameCollection": old, "to": new, "writeConcern": WC, "comment": {"operation": case}}
    original = Ref("original", Kind.UUID)
    if occupied:
        steps.extend((seed(new, OTHER), listing(new, Bind("destination", Kind.UUID, True))))
        for request in (cmd, {**cmd, "dropTarget": False}):
            steps.extend((admin("rename.occupied", request, fail()), listing(old, original),
                          listing(new, Ref("destination", Kind.UUID)), read(old, ROWS), read(new, OTHER)))
        cmd = {**cmd, "dropTarget": True}
    else:
        steps.extend((listing(new), wire(db, cmd, fail(), "rename.boundary"),
                      listing(old, original), listing(new)))
    if cursor:
        require(not restart, "cursor lifetime within one process")
        first = Contains({"id": Bind("before", Kind.LIVE_CURSOR), "ns": old, "firstBatch": ROWS[:1]})
        steps.append(wire(db, {"find": "old", "sort": {"_id": 1}, "batchSize": 1},
                          ok(cursor=first), "cursor.open", "cursor.reply"))
    steps.append(wire("admin", cmd, ok(), "rename.request", "rename.occupied" if occupied else "catalog.rename"))
    if cursor:
        more = {"getMore": Ref("before", Kind.LIVE_CURSOR), "collection": "old"}
        steps.append(wire(db, more, fail(), "rename.invalidate"))
    if restart:
        steps.append(admin("storage.flush", {"fsync": 1, "lock": False}, ok()))
    indexes = Bag([Contains({"key": {"_id": 1}, "name": "_id_"}), Contains(SECONDARY)])
    restored = read(new, ROWS, restart)
    if restart:
        restored = replace(restored, preserve=("original",))
    steps.extend((restored, listing(old), listing(new, original),
                  wire(db, {"listIndexes": "sold"}, reply(new, indexes), "rename.contents")))
    return History("rename_" + case, tuple(steps))


def across():
    old, new = "rename_origin.source", "rename_destination.archive"
    request = {"renameCollection": old, "to": new, "comment": 42, "writeConcern": WC}
    return History("rename_database", (seed(old, ROWS), listing(old, Kind.UUID), listing(new),
                                       admin("rename.request", request, ok()), listing(old),
                                       listing(new, Kind.UUID), read(new, ROWS)))


def boundaries():
    for direction in ("incoming", "outgoing"):
        old, new = "rename_" + direction + ".sales", "local.renamed_" + direction
        if direction == "outgoing":
            new, old = old, new
        cmd = {"renameCollection": old, "to": new, "writeConcern": WC}
        yield History("rename_local_" + direction, (
            seed(old, ROWS), listing(old, Bind("protected", Kind.UUID)), listing(new),
            admin("rename.boundary", cmd, fail()), listing(new),
            listing(old, Ref("protected", Kind.UUID)), read(old, ROWS)), "replica")
    s = Series("rename")
    s.create(META)
    s.insert(duplicate_rows())
    target = "sensors.new_name"
    s.steps.append(admin("rename.boundary", {"renameCollection": "sensors." + s.name, "to": target}, fail()))
    s.catalog()
    s.find()
    s.steps.append(listing(target))
    yield s.finish()


def histories():
    yield same("free")
    yield same("replace", occupied=True)
    yield same("invalidate", cursor=True)
    yield across()
    yield from boundaries()


def rename(c, name, *, database=None, drop=False, occupied=False):
    local = "$" in name
    accepted = not local and (not occupied or drop)
    opts = {"writeConcern": WC}
    req = {"api": "mongoc_collection_rename_with_opts", "collection": c.collection,
           "newName": name, "dropTarget": drop, "opts": opts}
    if database:
        req["newDatabase"] = database
    target = database or "contract"
    events = []
    result = {"success": accepted, "name": name if accepted else c.collection, "events": events}
    command = None
    rules = ("client.rename_local",)
    if not local:
        command = "renameCollection"
        rules = ("client.rename", "client.monitor")
        cmd = {command: "contract." + c.collection, "to": target + "." + name, **opts}
        if drop:
            cmd["dropTarget"] = True
        events.append({"name": command, "database": "admin",
                       "command": Contains(cmd, () if drop else ("dropTarget",))})
    if accepted:
        events.append({"name": "find", "database": target, "command": Contains({"find": name, "filter": {}})})
        result["rows"] = ROWS[:1]
    else:
        result["error"] = Contains({"invalidNamespace": local, "message": Kind.NONEMPTY,
                                    **({} if local else {"domain": "server"})})
    c.calls.append(Call(rules, command, req, Contains(result, ("error",) if accepted else ())))


def clients():
    for mode in ("free", "replace", "database"):
        c = Client("rename_" + mode)
        c.insert(ROWS[:1])
        rename(c, "bad$name")
        target = Client("rename_target_" + mode)
        if mode == "replace":
            target.insert(OTHER)
            c.calls.extend(target.calls)
            rename(c, target.collection, occupied=True)
        rename(c, target.collection, database="archive" if mode == "database" else None,
               drop=mode == "replace", occupied=mode == "replace")
        yield c.finish()
