"""Strict API v1 metadata and effects of validation, views and collation."""

from . import api_strict_fields as api, catalog_declarations as catalog, collation_catalog, placement, views
from .model import Model
from .operator_trials import WIRE
from .terms import Contains, History, Step, ok, require


SUITE = "stable-catalog-options"
PREFIX = "api_stable_catalog_"
VALIDATE = "api.stable_validator"
VIEW = "api.stable_views"
INDEX = "api.stable_collation"
CLIENT = "client.stable_catalog"
NAME = catalog.NAME
SCORE = {"score": {"$gte": 0}}
ORDER = {"_id": 1}
ROWS = [{"_id": 1, "score": 10}, {"_id": 2, "score": -10}]


def label(case, driver):
    return ("sc_" if driver else "sw_") + case


def strict(case, steps, rule, driver):
    converted = []
    for step in steps:
        require(not step.review and step.sequence is None and not step.reopen_before and not step.flags,
                "ordinary catalog request")
        request = dict(step.request)
        db = request.pop("$db")
        converted.append(api.command(rule, db, request, step.expect))
    plan = History(PREFIX + case, tuple(converted))
    return api.monitored(plan, CLIENT) if driver else plan


def validator(level, action, *, driver):
    case = "validate_" + level + "_" + action
    db = "catalog_" + label(case, driver)
    model = Model(case, NAME, db)
    old = {"validator": SCORE, "validationLevel": level, "validationAction": action}
    policy = {"validator": {"score": {"$gte": 20}},
              "validationLevel": "strict", "validationAction": "error"}

    def inspect(options):
        entry = Contains({"name": NAME, "type": "collection", "options": Contains(options)})
        query = {"listCollections": 1, "filter": {"name": NAME}, "$db": db}
        model.steps.append(Step((*WIRE, VALIDATE), query, placement.cursor([entry], db + ".$cmd.listCollections")))

    model.issue({"create": NAME, **old})
    inspect(old)
    model.issue({"insert": NAME, "documents": ROWS[:1]})
    model.issue({"insert": NAME, "documents": ROWS[1:]})
    # Establish a preexisting invalid row irrespective of the insert policy.
    if action == "error":
        model.issue({"insert": NAME, "documents": ROWS[1:], "bypassDocumentValidation": True})
    model.issue({"update": NAME, "updates": [{"q": {"_id": 2}, "u": {"$inc": {"score": 1}}}]})
    model.issue({"find": NAME, "sort": ORDER})
    model.issue({"collMod": NAME, **policy})
    inspect(policy)
    model.issue({"update": NAME, "updates": [{"q": {"_id": 1}, "u": {"$inc": {"score": 1}}}]})
    model.issue({"update": NAME, "updates": [{"q": {"_id": 2}, "u": {"$set": {"score": 20}}}]})
    model.issue({"find": NAME, "sort": ORDER})
    return strict(case, model.steps, VALIDATE, driver)


def view(*, driver):
    case = "view"
    model = views.Views(label(case, driver))
    for source, rows in (("one", ROWS), ("two", [{"_id": 3, "score": 30}, {"_id": 4, "score": -40}])):
        model.issue(source, {"insert": source, "documents": rows})
    for i, (base, predicate) in enumerate((("one", SCORE), ("one", {"score": {"$lt": 0}}),
                                            ("two", {"score": {"$lt": 0}}))):
        model.define(NAME, base, [{"$match": predicate}], modify=bool(i))
        model.describe(NAME)
        model.read({"find": NAME, "sort": ORDER})
    for source in ("one", "two"):
        model.issue(source, {"find": source, "sort": ORDER})
    return strict(case, model.steps, VIEW, driver)


def locale(case, mode, *, driver):
    model = catalog.Catalog(label(case, driver))
    if mode is None:
        model.create("primary", idIndex={**catalog.PRIMARY, "v": 2}, capped=False)
        model.metadata(idIndex=catalog.index())
        model.indexes([catalog.index()])
    else:
        require("version" not in mode, "explicit collation version is unstable")
        compiled = collation_catalog.effective(mode)
        model.create("collation", collation=mode)
        model.metadata(options=Contains({"collation": compiled}))
        model.add("collation", {"createIndexes": NAME, "indexes": [catalog.SECOND]}, ok())
        model.indexes([catalog.index(spec, collation=compiled) for spec in (catalog.PRIMARY, catalog.SECOND)])
    return strict(case, model.steps, INDEX, driver)


def histories(*, driver):
    for level in ("strict", "moderate"):
        for action in ("error", "warn"):
            yield validator(level, action, driver=driver)
    yield view(driver=driver)
    yield locale("primary", None, driver=driver)
    for name, mode in collation_catalog.accepted():
        if "version" not in mode:
            yield locale("locale_" + name, mode, driver=driver)


def independent(plan, index):
    return (3 if plan.name.startswith("driver-") else 2) <= index < len(plan.steps)
