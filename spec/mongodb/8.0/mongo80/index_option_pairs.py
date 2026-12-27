"""Single-field build, enumeration and removal tests on private index catalogs."""

from dataclasses import replace

from . import catalog_declarations as catalog
from .operator_trials import WIRE
from .option_pairs import monitored, rejection
from .placement import cursor
from .terms import Bag, History, Number, OrderedDocument, Step, ok, require


SUITE = "index-option-types"
BASIC = catalog.SECOND
EXTRA = {"key": {"other": -1}, "name": "by_other"}
OPTIONS = {
    "unique": True, "sparse": True, "hidden": True, "partialFilterExpression": {"score": {"$gt": 0}},
    "expireAfterSeconds": 3600, "storageEngine": {"wiredTiger": {"configString": "block_compressor=zlib"}},
    "collation": {"locale": "fr_CA", "strength": 3},
}
PLANE = {"bits": 24, "min": -100, "max": 100}
SPHERE = {"2dsphereIndexVersion": 3, "coarsestIndexedLevel": 5, "finestIndexedLevel": 20}
TEXT = {"weights": {"body": 2}, "default_language": "none", "language_override": "lang", "textIndexVersion": 3}
TOP = {"writeConcern": {"w": 1}, "commitQuorum": "majority", "comment": "writer"}
OTHER = {"source": 1, "tags": ["x", False]}


def options():
    for path in ("indexes", *TOP):
        yield "createIndexes", path
    for key in ("key", "name", *OPTIONS, *PLANE, *SPHERE, *TEXT, "wildcardProjection"):
        yield "createIndexes", "indexes[]." + key
    for path in ("index", "writeConcern", "comment"):
        yield "dropIndexes", path
    for path in ("cursor.batchSize", "comment"):
        yield "listIndexes", path


def definition(path):
    key = path.removeprefix("indexes[].")
    if key in PLANE:
        return {"key": {"xy": "2d"}, "name": "plane", **PLANE}
    if key in SPHERE:
        return {"key": {"loc": "2dsphere"}, "name": "sphere", **SPHERE}
    if key in TEXT:
        return {"key": {"body": "text"}, "name": "words", **TEXT}
    if key == "wildcardProjection":
        return {"key": {"$**": 1}, "name": "paths", "wildcardProjection": {"details": 1}}
    if key in OPTIONS:
        return {**BASIC, key: OPTIONS[key]}
    require(key in ("key", "name", "indexes", *TOP), "unknown index option")
    return BASIC


def stored(spec):
    if spec["name"] == "plane":
        return catalog.index(spec, min=-100.0, max=100.0)
    if spec["name"] == "words":
        return catalog.index(spec, key=OrderedDocument({"_fts": "text", "_ftsx": 1}), weights={"body": Number(2)})
    if "collation" in spec:
        return catalog.index(spec, collation=catalog.FRENCH)
    return catalog.index(spec)


def step(rule, body, reply):
    return Step((*WIRE, "option.index_" + rule), {**body, "$db": "contract"}, reply)


def listing(collection, definitions, **options):
    batch = Bag([catalog.index(), *(stored(d) for d in definitions)])
    return step("list", {"listIndexes": collection, **options}, cursor(batch, "contract." + collection))


def build(collection, definitions, before=1, *, implicit=False, **options):
    reply = ok(numIndexesBefore=before, numIndexesAfter=before + len(definitions))
    if implicit:
        reply = replace(reply, fields={**reply.fields, "createdCollectionAutomatically": True})
    reply = replace(reply, absent=(*reply.absent, "note"))
    return step("build", {"createIndexes": collection, "indexes": definitions, **options}, reply)


def remove(collection, spec, before, **options):
    return step("drop", {"dropIndexes": collection, "index": spec["name"], **options}, ok(nIndexesWas=before))


def history(command, path, *, driver):
    suffix = path.removeprefix("indexes[].").replace(".", "_")
    name = "index_type_" + command + "_" + suffix
    coll = ("c_" if driver else "w_") + name
    comment = path == "comment"
    extras = [EXTRA] if comment else []
    if command == "createIndexes":
        setup = step("init", {"create": coll}, ok())
        spec = definition(path)
        between = extras
        after = [*extras, spec]
        valid = build(coll, [spec], 1 + len(extras), **({path: TOP[path]} if path in TOP else {}))
        if comment:
            first = build(coll, extras, comment=OTHER)
    elif command == "dropIndexes":
        setup = build(coll, [BASIC, *extras], implicit=True)
        between, after = [BASIC], []
        valid = remove(coll, BASIC, 2, **({path: TOP[path]} if path in TOP else {}))
        if comment:
            first = remove(coll, EXTRA, 3, comment=OTHER)
    else:
        require(command == "listIndexes", "index operation")
        setup = build(coll, [BASIC], implicit=True)
        between = after = [BASIC]
        if comment:
            first = listing(coll, between, comment=OTHER)
            valid = listing(coll, between, comment="reader")
        else:
            valid = listing(coll, between, cursor={"batchSize": 3})
    if not comment:
        first = rejection(valid.rules, valid.request, path, "option.index_type")
    steps = (setup, first, listing(coll, between), valid, listing(coll, after))
    return History(name, steps, "replica" if path == "commitQuorum" else "standalone")


def histories(*, driver):
    for command, path in options():
        wire = history(command, path, driver=driver)
        yield monitored(wire, "client.index_pair") if driver else wire
