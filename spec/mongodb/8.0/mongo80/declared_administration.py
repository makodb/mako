"""Object selectors, administrative settings and range limits on private fixtures."""

from dataclasses import replace

from . import cluster_parameters as cluster, configured, metadata, node_admin, query_settings, range_size
from .declared_catalog import rejected
from .model import Model
from .option_pairs import monitored
from .terms import History, Long


SUITE = "declaration-administration"
PREFIX = "typed_admin_"
GET = "declaration.parameter_type"
FCV = "declaration.confirm_type"
META = "declaration.api_version_type"
LIMIT = "declaration.scan_limit_type"
SHAPE = "declaration.settings_type"


def confirmation(*, driver):
    # Reassert the active version on a private standalone.
    version, confirm = node_admin.version(), node_admin.confirm()
    bad = replace(rejected(confirm, "confirm", FCV), invalid_type="confirm")
    steps = (version, bad, version, confirm, version)
    plan = History(PREFIX + "confirm", steps)
    return monitored(plan, "client.declared_admin") if driver else plan


def ordinary():
    _, all_fields, detail, startup, runtime = configured.selections().steps
    for path, control in (("allParameters", all_fields), ("showDetails", detail), ("setAt", runtime)):
        bad = rejected(control, "getParameter." + path, GET)
        yield History(PREFIX + path, (all_fields, bad, control, startup))

    catalog = cluster.Catalog()
    names = [cluster.LIMIT, cluster.IMAGES]
    initial = catalog.get(names)
    visible = catalog.get(names, omit=True)
    bad = rejected(visible, "omitInFTDC", GET)
    yield History(PREFIX + "omitInFTDC", (initial, bad, visible, initial), "replica")


def api_version(side):
    db = "catalog_declared_api_" + side
    model = Model("metadata", "items", db)
    model.issue({"insert": "items", "documents": [{"_id": 1, "item": "sample", "price": 7}]})
    model.issue({"createIndexes": "items", "indexes": [metadata.TEXT]})
    catalogs = {(db, "items"): model.state.catalog}
    strict = metadata.check_metadata(catalogs, db, "items")
    loose = metadata.check_metadata(catalogs, db, "items", strict=False)
    bad = rejected(strict, "apiParameters.version", META)
    return History(PREFIX + "api_version", (*model.steps, bad, strict, loose))


def sizes(side):
    for path, value in (("maxObjects", Long(1)), ("maxSize", 63)):
        plan = range_size.limited(side + "_" + path, **{path: value})
        seed, local, admin, full, read = plan.steps
        steps = (seed, rejected(local, path, LIMIT), local, rejected(admin, path, LIMIT), admin, full, read)
        yield History(PREFIX + path, steps)


def shape(side):
    sample = query_settings.Settings("declared_" + side)
    sample.inventory()
    sample.hinted()
    steps = sample.m.steps
    control = steps[-1]
    steps.insert(-2, rejected(control, "settings", SHAPE))
    sample.inventory(debug=True)
    sample.read(3)
    sample.remove(by_hash=False)
    sample.inventory()
    sample.read(3)
    return replace(sample.finish(), name=PREFIX + "settings")


def independent(plan, index):
    if plan.name.endswith("_settings"):
        # The insert and index are prerequisites. The typed reply binds a hash.
        return index > 2 and index != 5
    if plan.name.endswith("_api_version"):
        return index > 2
    return True


def histories(*, driver):
    yield confirmation(driver=driver)
    side = "c" if driver else "w"
    for plan in (*ordinary(), api_version(side), *sizes(side), shape(side)):
        yield monitored(plan, "client.declared_admin") if driver else plan
