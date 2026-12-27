"""Sealed raw histories for storage flags, temporary namespaces and replay fields."""

from dataclasses import replace

from . import catalog_storage as storage, oplog_replay as replay
from .declared_catalog import rejected
from .placement import cursor
from .terms import Contains, History, Kind, Ref, fail


SUITE = "declaration-storage"
PREFIX = "typed_storage_"


def record_ids():
    fixture = storage.ids(True, suffix="_types")
    flag, _, absent, create, present, insert, disable, removed, read, *_ = fixture.steps
    create_error = rejected(create, storage.FIELD, "declaration.record_type")
    disable_error = rejected(disable, storage.FIELD, "declaration.record_type")
    steps = (flag, create_error, absent, create, present, insert, disable_error,
             present, read, disable, removed, read)
    return History(PREFIX + "ids", steps, fixture.profile)


def temporary(stay):
    fixture = storage.rename(stay, suffix="_types")
    create, original, rename, absent, target = fixture.steps
    bad = rejected(rename, "stayTemp", "declaration.temporary_type")
    row = Contains({"name": "stage", "options": Contains({"temp": True}),
                    "info": Contains({"uuid": Ref("temp", Kind.UUID)})})
    preserved = replace(original, expect=cursor([row]))
    missing = replace(target, expect=cursor([]))
    name = PREFIX + ("keep" if stay else "clear")
    return History(name, (create, original, bad, preserved, missing, rename, absent, target), fixture.profile)


def replay_options(path):
    model = replay.start("types_" + path)
    model.issue({"find": model.collection, "filter": {}, "sort": {"_id": 1}})
    entries = [replay.update(model, 1, 31), replay.update(model, 2, 32)]
    records = [{"_id": 1, "value": 31}, {"_id": 2, "value": 32}]
    plan = replay.replay(model, "upsert", entries, replay.applied(2), records, alwaysUpsert=True)
    seed, before, valid, after = plan.steps
    if path == "preCondition":
        # Even an empty, well-typed precondition has been removed.
        control = replace(valid, rules=(*storage.FRAME, "replay.invalid"),
                          request={**valid.request, "preCondition": []}, expect=fail(6711600))
        bad = rejected(control, path, "declaration.replay_type")
        steps = (seed, bad, before, control, before, valid, after)
    else:
        bad = rejected(valid, path, "declaration.replay_type")
        steps = (seed, bad, before, valid, after)
    return History(PREFIX + path, steps, "replica")


def histories():
    yield record_ids()
    yield temporary(True)
    yield temporary(False)
    yield replay_options("alwaysUpsert")
    yield replay_options("preCondition")
