"""Typed collection options, discovery and database-local catalog changes."""

from dataclasses import replace

from . import catalog_declarations as catalog, clustered, encrypted_catalog as qe, measurements, renames
from .operator_trials import WIRE
from .option_pairs import monitored, rejection
from .placement import cursor
from .terms import Bind, Contains, History, Kind, Number, Ref, Step, ok, require


SUITE = "catalog-option-types"
COLL = "records"
SOURCE = "base"
ENGINE = {"wiredTiger": {"configString": "block_compressor=zlib"}}
VALIDATOR = {"score": {"$gte": 0}}
VIEW = {"viewOn": SOURCE, "pipeline": [{"$match": {"_id": 1}}]}
CAP = {"capped": True, "size": 8192, "max": 2}
COMMENT = {"source": "catalog", "tags": [1, True]}
TEXT = {"comment": "catalog"}
CONCERN = {"writeConcern": {"w": 1}}
SERIES = {"timeField": measurements.DEFAULT, "metaField": measurements.META,
          "granularity": {**measurements.DEFAULT, "granularity": "minutes"},
          **{k: {**measurements.DEFAULT, **measurements.CUSTOM} for k in measurements.CUSTOM}}
CREATE = {
    **{k: CAP for k in CAP}, **{k: VIEW for k in VIEW},
    **{"timeseries." + k: {"timeseries": v} for k, v in SERIES.items()},
    "expireAfterSeconds": {"timeseries": measurements.DEFAULT, "expireAfterSeconds": 3600},
    "clusteredIndex": {"clusteredIndex": {**clustered.BASE, "name": "owner"}},
    "changeStreamPreAndPostImages": {"changeStreamPreAndPostImages": {"enabled": True}},
    "storageEngine": {"storageEngine": ENGINE}, "indexOptionDefaults": {"indexOptionDefaults": {"storageEngine": ENGINE}},
    "validator": {"validator": VALIDATOR},
    "validationLevel": {"validator": VALIDATOR, "validationLevel": "moderate"},
    "validationAction": {"validator": VALIDATOR, "validationAction": "warn"},
    "collation": {"collation": {"locale": "fr_CA", "strength": 3}},
    "encryptedFields": {"encryptedFields": qe.encrypted()}, "writeConcern": CONCERN, "comment": TEXT,
}
REPLICA = ("changeStreamPreAndPostImages", "encryptedFields")


def options():
    for path in CREATE:
        yield "create", path
    for name in ("listCollections", "listDatabases"):
        for path in ("filter", "nameOnly", "authorized" + name[4:], "comment"):
            yield name, path
    for name in ("drop", "dropDatabase", "renameCollection"):
        for path in ("writeConcern", "comment"):
            yield name, path
    for path in ("to", "dropTarget"):
        yield "renameCollection", path


def step(db, label, body, expected):
    return Step((*WIRE, "option.catalog_" + label), {**body, "$db": db}, expected)


def metadata(name, options):
    kind = "view" if "viewOn" in options else "timeseries" if "timeseries" in options else "collection"
    stored = {k: v for k, v in options.items() if k not in ("writeConcern", "comment")}
    for key in ("size", "max", "expireAfterSeconds"):
        if key in stored:
            stored[key] = Number(stored[key], True)
    if "timeseries" in stored:
        ts = stored["timeseries"]
        values = {k: Number(v, True) if k in measurements.CUSTOM else v for k, v in ts.items()}
        stored["timeseries"] = Contains(values, () if "metaField" in ts else ("metaField",))
    if "clusteredIndex" in stored:
        stored["clusteredIndex"] = clustered.definition(stored["clusteredIndex"], "owner")
    if "collation" in stored:
        stored["collation"] = catalog.FRENCH
    if "encryptedFields" in stored:
        stored["encryptedFields"] = qe.schema(stored["encryptedFields"])
    return Contains({"name": name, "type": kind, "options": Contains(stored, ("comment", "writeConcern"))})


def inventory(db, name, rows):
    return step(db, "read", {"listCollections": 1, "filter": {"name": name}},
                cursor(rows, db + ".$cmd.listCollections"))


def wrong(control, path):
    return rejection(control.rules, control.request, path, "option.catalog_type")


def creation(db, path):
    base = db + "." + SOURCE
    yield renames.seed(base, renames.ROWS)
    options = CREATE[path]
    control = step(db, "create", {"create": COLL, **options}, ok())
    if path == "comment":
        yield step(db, "create", {"create": "second", "comment": COMMENT}, ok())
        yield inventory(db, "second", [metadata("second", {})])
    else:
        yield wrong(control, path)
        yield inventory(db, COLL, [])
    yield control
    yield inventory(db, COLL, [metadata(COLL, options)])
    yield renames.read(base, renames.ROWS)
    if path in VIEW:
        yield renames.read(db + "." + COLL, renames.ROWS[:1])


def visible(db, command, *, exists=True, **options):
    if command == "listDatabases":
        request = {command: 1, "filter": {"name": db}, "nameOnly": True, **options}
        return step("admin", "visible", request, ok(databases=[{"name": db}] if exists else []))
    require(command == "listCollections", "catalog listing")
    request = {command: 1, "filter": {"name": COLL}, "nameOnly": True, **options}
    rows = [{"name": COLL, "type": "collection"}] if exists else []
    return step(db, "visible", request, cursor(rows, db + ".$cmd.listCollections"))


def discovery(db, name, path):
    namespace = db + "." + COLL
    yield renames.seed(namespace, renames.ROWS)
    extra = {path: True} if path.startswith("authorized") else TEXT if path == "comment" else {}
    control = visible(db, name, **extra)
    yield visible(db, name, comment=COMMENT) if path == "comment" else wrong(control, path)
    yield control
    yield renames.read(namespace, renames.ROWS)


def removal(db, name, path):
    namespace = db + "." + COLL
    listing = "listCollections" if name == "drop" else "listDatabases"

    def drop(database, options):
        if name == "drop":
            result = ok(ns=database + "." + COLL, nIndexesWas=1)
            return step(database, "remove", {"drop": COLL, **options}, result)
        return step(database, "remove", {"dropDatabase": 1, **options}, ok())

    yield renames.seed(namespace, renames.ROWS)
    control = drop(db, TEXT if path == "comment" else CONCERN)
    if path == "comment":
        other = db + "_extra"
        yield renames.seed(other + "." + COLL, renames.OTHER)
        yield drop(other, {"comment": COMMENT})
        yield visible(other, listing, exists=False)
    else:
        yield wrong(control, path)
    yield visible(db, listing)
    yield renames.read(namespace, renames.ROWS)
    yield control
    yield visible(db, listing, exists=False)


def rename(db, path):
    old, target = db + "." + SOURCE, db + "." + COLL
    yield renames.seed(old, renames.ROWS)
    yield renames.listing(old, Bind("original", Kind.UUID))
    same = Ref("original", Kind.UUID)
    if path == "dropTarget":
        yield renames.seed(target, renames.OTHER)
    extra = {"to": {}, "dropTarget": {"dropTarget": True}, "comment": TEXT, "writeConcern": CONCERN}[path]
    control = step("admin", "rename", {"renameCollection": old, "to": target, **extra}, ok())
    if path == "comment":
        yield replace(control, request={**control.request, "comment": COMMENT})
        yield renames.listing(old)
        yield renames.listing(target, same)
        control = replace(control, request={**control.request, "renameCollection": target, "to": old})
        old, target = target, old
    else:
        yield wrong(control, path)
        yield renames.listing(old, same)
        yield renames.read(old, renames.ROWS)
        if path == "dropTarget":
            yield renames.read(target, renames.OTHER)
        else:
            yield renames.listing(target)
    yield control
    yield renames.listing(old)
    yield renames.listing(target, same)
    yield renames.read(target, renames.ROWS)


def history(name, path, *, driver):
    label = "catalog_type_" + name + "_" + path.replace(".", "_")
    db = ("c_" if driver else "w_") + label
    if name == "create":
        steps = creation(db, path)
    elif name == "renameCollection":
        steps = rename(db, path)
    elif name in ("drop", "dropDatabase"):
        steps = removal(db, name, path)
    else:
        steps = discovery(db, name, path)
    return History(label, tuple(steps), "replica" if path in REPLICA else "standalone")


def independent(plan, index):
    label = plan.name.removeprefix("driver-")
    # Identity and extra data setup must complete before an attempt.
    if label.startswith("catalog_type_renameCollection_"):
        return index > (3 if label.endswith("_dropTarget") else 2)
    if label.startswith("catalog_type_drop") and label.endswith("_comment"):
        return index > 2
    return index > 1


def histories(*, driver):
    for name, path in options():
        wire = history(name, path, driver=driver)
        yield monitored(wire, "client.catalog_pair") if driver else wire
