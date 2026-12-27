"""Continuation after a getMore naming the wrong or an empty collection."""

from dataclasses import replace

from .model import Model
from .operator_trials import WIRE, failure
from .option_pairs import monitored
from .terms import Step


PREFIX = "cursor_collection_"
SUITE = "cursor-collection"
WRONG = "invalid_namespace_for_getMore_test"


def history(label, name, code, *, driver):
    collection = ("c_" if driver else "w_") + PREFIX + label
    m = Model(PREFIX + label, collection)
    m.issue({"insert": collection, "documents": [{"_id": i, "a": i} for i in range(10)]})
    handle = m.issue({"find": collection, "sort": {"_id": 1}, "batchSize": 2})
    # Only the command on the original namespace advances the model.
    m.issue({"getMore": handle, "collection": collection})
    valid = m.steps.pop()
    wrong = {**valid.request, "collection": name}
    m.steps.append(Step((*WIRE, "cursor.name_" + label), wrong, failure(code)))
    m.steps.append(replace(valid, rules=(*valid.rules, "cursor.after_name")))
    return m.finish()


def independent(plan, index):
    return index == 3  # Only after the same live id has been bound.


def histories(*, driver):
    for label, name, code in (("wrong", WRONG, 13), ("empty", "", None)):
        plan = history(label, name, code, driver=driver)
        yield monitored(plan, "client.cursor_collection") if driver else plan
