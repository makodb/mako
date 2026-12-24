"""Supplied pipeline upserts, shared by update and bulkWrite."""

from dataclasses import replace

from .bulk import Bulk
from .model import Model

SUITE = "supplied-upserts"
COLL = "entries"


def change(bulk, case):
    pipeline = [{"$set": {"value": 7}}]
    doc = {"new": {"value": 5, "seed": True}}
    flags = {"upsert": case != "disabled", "upsertSupplied": case != "ordinary"}
    if case == "empty":
        doc = {}
    if case == "scalar":
        doc = {"new": 1}
    if case not in ("absent", "ordinary"):
        flags["constants" if bulk else "c"] = doc
    if bulk:
        return {"update": 0, "filter": {"_id": 1}, "updateMods": pipeline, **flags}
    return {"q": {"_id": 1}, "u": pipeline, **flags}


def plan(bulk, case, sequence):
    verb = "bulk" if bulk else "update"
    name = "supplied_" + verb + "_" + case + ("_sequence" if sequence else "_body")
    store = Bulk(name, (COLL,)) if bulk else Model(name, COLL, name)

    def issue():
        item = change(bulk, case)
        if bulk:
            store.issue([item], sequences=sequence)
        else:
            store.issue({"update": COLL, "updates": [item]}, sequence="updates" if sequence else None)

    def read():
        if bulk:
            store.read()
        else:
            store.issue({"find": COLL, "sort": {"_id": 1}})

    issue()
    if case in ("ordinary", "insert"):
        read()
        issue()
        read()
        issue()
    if not bulk:
        read()
    return store.finish()


def batch(bulk, ordered, sequence):
    verb = "bulk" if bulk else "update"
    name = f"supplied_batch_{verb}_{int(ordered)}_{int(sequence)}"
    items = []
    for i, case in enumerate(("insert", "empty", "insert", "scalar")):
        item = change(bulk, case)
        item["filter" if bulk else "q"] = {"_id": i}
        items.append(item)
    if bulk:
        store = Bulk(name, (COLL,))
        store.issue(items, ordered=ordered, sequences=sequence, errors_only=sequence)
    else:
        store = Model(name, COLL, name)
        store.issue({"update": COLL, "updates": items, "ordered": ordered},
                    sequence="updates" if sequence else None)
        store.issue({"find": COLL, "sort": {"_id": 1}})
    return store.finish()


def field_types(control):
    from .declared_booleans import errors
    from .placement import cursor
    write, read = control.steps[:2]
    path = ("ops" if write.command == "bulkWrite" else "updates") + "[].upsertSupplied"
    empty = replace(read, expect=cursor([], read.expect.fields["cursor"].fields["ns"]))
    framing = tuple(r for r in write.rules if r in ("wire.sequence", "bulk.sequences"))
    steps = []
    for bad in errors(write, path, rule="declaration.upsert_supplied"):
        steps.extend((replace(bad, rules=(*bad.rules, *framing), sequence=write.sequence), empty))
    return replace(control, steps=(*steps, *control.steps))


def histories():
    for bulk in (False, True):
        for ordered in (False, True):
            for sequence in (False, True):
                yield batch(bulk, ordered, sequence)
        for case in ("ordinary", "insert", "disabled", "absent", "empty", "scalar"):
            for sequence in (False, True):
                control = plan(bulk, case, sequence)
                yield field_types(control) if case == "insert" else control
