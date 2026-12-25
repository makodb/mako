"""Multi updates with upsert, including item versus summary counts."""

from .bulk import Bulk
from .bulk_client import execute, readback
from .client import ClientHistory
from .terms import History


def rounds(ordered):
    # Grow both namespaces, reusing an identifier across them. Revisit
    # exactly one existing document in the second round of point updates.
    def point(ns, key, value):
        return {"update": ns, "filter": {"_id": key}, "multi": True,
                "upsert": True, "updateMods": {"$set": {"v": value}}}

    yield [point(0, 7, 1), point(1, 7, 2), point(0, 9, 3)]
    yield [point(0, 7, 2), point(1, 8, 4)]
    yield [point(0, 7, 2), point(1, 8, 4)]
    if ordered:
        # Each namespace has two matches, one of which already has v=2.
        for _ in range(2):
            yield [{"update": i, "filter": {}, "multi": True, "upsert": True,
                    "updateMods": {"$set": {"v": 2}}} for i in range(2)]


def settings():
    for ordered in (True, False):
        for verbose in (True, False):
            yield f"bulk_many_{int(ordered)}_{int(verbose)}", ordered, verbose


def histories():
    for name, ordered, verbose in settings():
        m = Bulk(name)
        for ops in rounds(ordered):
            m.issue(ops, ordered=ordered, errors_only=not verbose,
                    batch_size=1 if ordered and verbose else None)
            m.read()
        yield History(name, tuple(m.steps))


def clients():
    for name, ordered, verbose in settings():
        names = [f"contract.{name}_{i}" for i in range(2)]
        state, calls = {}, []
        for ops in rounds(ordered):
            models = [{"updateMany": {"namespace": names[op["update"]],
                                      "filter": op["filter"], "upsert": True,
                                      "update": op["updateMods"]}} for op in ops]
            call, state = execute(state, {"ordered": ordered, "verboseResults": verbose, "models": models})
            calls.extend((call, *readback(state)))
        yield ClientHistory("driver-" + name, tuple(calls))
