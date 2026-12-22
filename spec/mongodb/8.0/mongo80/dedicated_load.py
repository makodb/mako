"""Drain an application database from config before converting the server."""

from dataclasses import replace

from . import collection_move, dedicated, owners, redistribution, replica, routing
from .model import Model
from .terms import Bag, Bind, Contains, History, Kind, Number, Ref, Step, WallDelay, ok, require


SUITE = "dedicated-load"


def outstanding(db, collections, *, start=False):
    require(collections and len(set(collections)) == len(collections), "distinct outstanding collections")
    names = Bag([db + "." + coll for coll in collections])
    work = {"dbsToMove": [db], "collectionsToMove": names}
    if start:
        reply = ok(state="started", shard=routing.SHARD, **work)
        rule = "dedicated.loaded_start"
    else:
        # As with empty-primary conversion schedules, internal chunk
        # migration is independent of this application work list.
        counts = Contains({"dbs": Number(1, True), "collectionsToMove": Number(len(collections), True),
                           "jumboChunks": Number(0, True), "chunks": Kind.NONNEGATIVE})
        reply = ok(state="ongoing", remaining=counts, **work)
        rule = "dedicated.loaded_pending"
    return routing.admin(rule, {dedicated.COMMAND: 1}, reply)


def discard(m):
    return Step((*routing.WIRE, "catalog.drop", "dedicated.dispose"),
                {"drop": m.collection, "$db": m.database}, ok())


def relocate(m):
    ns = m.database + "." + m.collection
    before = Bind("relocationStart", Kind.WALL_TIME)
    elapsed = WallDelay(Ref(before.name, before.kind), redistribution.FIVE_MINUTES_MS)
    yield routing.admin("transfer.clock", {"hello": 1}, ok(msg="isdbgrid", localTime=before))
    yield routing.admin("dedicated.relocate", {"moveCollection": ns, "toShard": owners.SHARD}, ok())
    yield routing.admin("transfer.clock", {"hello": 1}, ok(msg="isdbgrid", localTime=elapsed))
    yield collection_move.metadata(ns)


def check_recipient(m):
    for read in dedicated.read(m):
        yield replace(read, rules=(*read.rules, "dedicated.loaded_data"))


def program(move, *, restart=False):
    require(type(move) is type(restart) is bool, "one drain path")
    name = "dedicated_load_" + ("move" if move else "drop") + ("_restart" if restart else "")
    db = "route_" + name
    items, scratch = (Model(name, collection, db) for collection in ("items", "scratch"))
    _, select = owners.assignment(db, routing.SHARD)
    steps = [select, owners.primary_row(db, routing.SHARD)]
    for m in (items, scratch):
        owners.route(m, {"insert": m.collection, "documents": owners.items(m.collection)})
        steps.extend((m.steps.pop(), collection_move.owner(m, routing.SHARD), *owners.resident(m, routing.SHARD)))
    both = (items.collection, scratch.collection)
    one = outstanding(db, (items.collection,))
    steps.extend((outstanding(db, both, start=True), dedicated.listing("draining"),
                  outstanding(db, both), discard(scratch), one))
    if restart and not move:
        steps.extend(dedicated.restart("draining"))
        steps.extend((one, *owners.resident(items, routing.SHARD)))
    if move:
        steps.extend(relocate(items))
        if restart:
            steps.extend(dedicated.restart("draining"))
        steps.extend((collection_move.owner(items, owners.SHARD), *check_recipient(items)))
    else:
        steps.append(discard(items))
    # The last unsharded collection is gone. The database primary is
    # independent and still prevents completion.
    steps.extend((routing.admin("dedicated.blocked", {dedicated.COMMAND: 1}, dedicated.ongoing(db)),
                  owners.primary_row(db, routing.SHARD)))
    change = owners.change(db, owners.SHARD)
    steps.append(replace(change, rules=(*routing.WIRE, "dedicated.reassign")) if move else change)
    steps.append(owners.primary_row(db, owners.SHARD))
    if move:
        steps.extend(check_recipient(items))
    finish = routing.admin("dedicated.complete", {dedicated.COMMAND: 1}, ok(state="completed", shard=routing.SHARD))
    steps.extend((replace(finish, pending=dedicated.ongoing()), dedicated.listing("only"),
                  dedicated.catalog(), owners.primary_row(db, owners.SHARD)))
    if move:
        owners.route(items, {"update": items.collection, "updates": [{"q": {"_id": 3}, "u": {"$inc": {"v": 7}}}]})
        edit = items.steps.pop()
        steps.extend((replace(edit, rules=(*edit.rules, "dedicated.loaded_data")), *check_recipient(items)))
    else:
        steps.extend(dedicated.write(db, "fresh", owners.SHARD))
    steps.extend((routing.admin("dedicated.restore", {"transitionFromDedicatedConfigServer": 1}, ok()),
                  dedicated.listing("restore"), owners.primary_row(db, owners.SHARD)))
    if move:
        steps.extend(check_recipient(items))
    return History(name, tuple(steps), replica.SHARDS)


def histories():
    return [program(False), program(True)]


def recovery():
    return [program(False, restart=True), program(True, restart=True)]
