"""Detailed listDatabases sizes for an isolated filtered catalog."""

from . import replica
from .model import Model
from .routing import SHARD, admin
from .terms import Bind, Contains, DiskMiB, History, Kind, Long, Ref, SameInteger, ok

SUITE = "database-sizes"
TOTALS = ("totalSize", "totalSizeMb")


def listing(name, profile, *, exists, names=False, serial=0):
    db = {"name": name}
    opts = {"listDatabases": 1, "filter": db, "nameOnly": names}
    routed = profile == replica.ROUTER
    if names:
        reply = Contains(ok(databases=[db] if exists else []).fields, TOTALS)
        return admin("sizes.names", opts, reply)
    if not exists:
        return admin("sizes.filtered", opts, ok(databases=[], totalSize=Long(0), totalSizeMb=Long(0)))
    size = Ref("disk" + str(serial), Kind.COUNTER)
    item = {**db, "sizeOnDisk": Bind(size.name, size.kind), "empty": False}
    if routed:
        item["shards"] = {SHARD: SameInteger(size)}
    row = Contains(item, () if routed else ("shards",))
    answer = ok(databases=[row], totalSize=size, totalSizeMb=DiskMiB(size))
    return admin("sizes.routed" if routed else "sizes.local", opts, answer)


def filtered(profile):
    db = "catalog_listed_" + profile
    m = Model(db, "records", db)
    m.steps.append(listing(db, profile, exists=False))
    m.issue({"insert": m.collection, "documents": [{"_id": 1, "text": "catalog"}]})
    m.steps.append(listing(db, profile, exists=True))
    m.steps.append(listing(db, profile, exists=True, names=True))
    m.issue({"createIndexes": m.collection, "indexes": [{"name": "text_1", "key": {"text": 1}}]})
    m.steps.append(listing(db, profile, exists=True, serial=1))
    m.issue({"find": m.collection})
    return History(db, tuple(m.steps), profile)


def histories():
    for profile in ("standalone", "replica", replica.ROUTER):
        yield filtered(profile)
