"""Catalog constraints with a one-field repair and state checks."""

from . import catalog_option_pairs as catalog, renames
from .operator_trials import WIRE, failure
from .option_pairs import malformed, monitored
from .terms import History, Step, ok


SUITE = "catalog-names"
PREFIX = "catalog_names_"
DEFAULTS = "indexOptionDefaults.storageEngine"
FIELDS = (
    ("view", "viewOn", "", None, "catalog.view_name"),
    ("clock", "timeseries.timeField", "sub.time", 72, "catalog.series_name"),
    ("label", "timeseries.metaField", "sub.meta", 72, "catalog.series_name"),
    ("same", "timeseries.metaField", "time", 72, "catalog.series_name"),
    ("reserved", "timeseries.metaField", "_id", None, "series.reject"),
    ("storage", DEFAULTS + ".wiredTiger", "block_compressor=zlib", None, "engine.invalid"),
)


def create(db, path, value, code, rule):
    selected = path if not path.startswith(DEFAULTS) else "indexOptionDefaults"
    seed, _, empty, control, *checks = catalog.creation(db, selected)
    yield seed
    yield Step((*WIRE, rule), malformed(control.request, path, value), failure(code))
    yield empty
    if path.startswith("timeseries."):
        yield catalog.inventory(db, "system.buckets." + catalog.COLL, [])
    yield control
    yield from checks


def modify(db):
    # Replace only the source, keeping the same pipeline. The two
    # collections give different results for the same match.
    source = db + "." + catalog.SOURCE
    view = db + "." + catalog.COLL
    yield renames.seed(source, renames.ROWS)
    yield renames.seed(db + ".other", renames.OTHER)
    yield catalog.step(db, "create", {"create": catalog.COLL, **catalog.VIEW}, ok())
    original = catalog.inventory(db, catalog.COLL, [catalog.metadata(catalog.COLL, catalog.VIEW)])
    first = renames.read(view, renames.ROWS[:1])
    yield original
    yield first
    changed = {**catalog.VIEW, "viewOn": "other"}
    request = {"collMod": catalog.COLL, **changed, "$db": db}
    yield Step((*WIRE, "catalog.view_name"), {**request, "viewOn": ""}, failure(None))
    yield original
    yield first
    yield Step((*WIRE, "catalog.view_repair"), request, ok())
    yield catalog.inventory(db, catalog.COLL, [catalog.metadata(catalog.COLL, changed)])
    yield renames.read(view, [])
    yield renames.read(source, renames.ROWS)
    yield renames.read(db + ".other", renames.OTHER)


def independent(plan, index):
    return index >= (6 if plan.name.endswith("_modify") else 2)


def histories(*, driver):
    prefix = "names_c_" if driver else "names_w_"
    for label, *args in (*FIELDS, ("modify",)):
        db = prefix + label
        steps = modify(db) if not args else create(db, *args)
        plan = History(PREFIX + label, tuple(steps))
        yield monitored(plan, "client.catalog_names") if driver else plan
