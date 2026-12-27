"""One-field contrasts for release declarations outside the manual option ledger."""

from . import catalog_declarations as catalog, catalog_option_pairs as options, clustered, measurements
from .operator_trials import WIRE, failure
from .option_pairs import malformed, monitored
from .placement import cursor
from .terms import Bag, Contains, History, Step, ok, require


SUITE = "declaration-catalog"
PREFIX = "release_catalog_"
COLL = catalog.NAME
SPEC = {**clustered.BASE, "v": 2, "name": "owner"}
CREATES = {
    "autoIndexId": {"autoIndexId": True},
    "timeseries": {"timeseries": measurements.DEFAULT},
    "changeStreamPreAndPostImages.enabled": options.CREATE["changeStreamPreAndPostImages"],
    **{"clusteredIndex." + field: {"clusteredIndex": SPEC} for field in SPEC},
}
BUILDS = {"v": 2, "isTimeseriesNamespace": False, "returnOnStart": False}
LISTS = {"cursor": {"batchSize": 8}, "includeBuildUUIDs": False, "includeIndexBuildInfo": False,
         "isTimeseriesNamespace": False}


def subjects():
    for path in CREATES:
        yield "create", path
    for path in BUILDS:
        yield "createIndexes", path
    for path in LISTS:
        yield "listIndexes", path
    yield "listCollections", "cursor"


def rejected(control, path, rule):
    return Step((*WIRE, rule), malformed(control.request, path), failure(None))


def entry(settings):
    if "autoIndexId" in settings:
        return Contains({"name": COLL, "type": "collection", "idIndex": catalog.index()})
    if "clusteredIndex" in settings:
        stored = Contains({"clusteredIndex": Contains(SPEC)})
        return Contains({"name": COLL, "type": "collection", "options": stored})
    return options.metadata(COLL, settings)


def cases(db, command, path):
    def issue(body, reply):
        return Step((*WIRE, "declaration.catalog_control"), {**body, "$db": db}, reply)

    def listed(*specs, **opts):
        indexes = Bag([catalog.index(), *(catalog.index(s) for s in specs)])
        return issue({"listIndexes": COLL, **opts}, cursor(indexes, db + "." + COLL))

    empty = options.inventory(db, COLL, [])
    if command == "create":
        settings = CREATES[path]
        control = issue({command: COLL, **settings}, ok())
        yield empty
        yield rejected(control, path, "declaration.create_shape")
        yield empty
        yield control
        yield options.inventory(db, COLL, [entry(settings)])
        if "clusteredIndex" in settings:
            yield issue({"listIndexes": COLL}, cursor([catalog.index(SPEC, clustered=True)], db + "." + COLL))
        return
    yield issue({"create": COLL}, ok())
    if command == "createIndexes":
        control = issue({command: COLL, "indexes": [catalog.SECOND], path: BUILDS[path]},
                        ok(numIndexesBefore=1, numIndexesAfter=2))
        yield rejected(control, path, "declaration.build_shape")
        yield listed()
        yield control
        yield listed(catalog.SECOND)
        return
    if command == "listIndexes":
        control = listed(**{path: LISTS[path]})
    else:
        require(command == "listCollections" and path == "cursor", "catalog cursor control")
        control = issue({command: 1, "filter": {"name": COLL}, "cursor": {"batchSize": 8}},
                        cursor([entry({"autoIndexId": True})], db + ".$cmd.listCollections"))
    yield rejected(control, path, "declaration.list_shape")
    yield listed()
    yield control
    yield options.inventory(db, COLL, [entry({"autoIndexId": True})])


def history(command, path, *, driver):
    name = PREFIX + command + "_" + path.replace(".", "_")
    db = ("c_" if driver else "w_") + name
    profile = "replica" if path in ("changeStreamPreAndPostImages.enabled", "returnOnStart") else "standalone"
    return History(name, tuple(cases(db, command, path)), profile)


def histories(*, driver):
    for command, path in subjects():
        plan = history(command, path, driver=driver)
        yield monitored(plan, "client.declared_catalog") if driver else plan
