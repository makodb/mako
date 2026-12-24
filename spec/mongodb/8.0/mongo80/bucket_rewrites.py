"""Exercise router-to-shard rewrites through the owned cluster's direct connection."""

from dataclasses import replace

from . import replica
from .bulk import Bulk
from .measurements import META, batch
from .sample_markers import internal_client
from .series_changes import MutableSeries
from .terms import Bag, Contains, Millis, Number, OneOf, Step, fail, ok, require

SUITE = "bucket-rewrites"
FLAG = "isTimeseriesNamespace"
ROWS = [{"_id": i, "time": Millis(i * 1000), "meta": label, "value": i}
        for i, label in enumerate(("red", "blue", "red"), 1)]


def series(label):
    s = MutableSeries("rewrite_" + label)
    s.create(META)
    s.steps.append(internal_client())
    return s


def bucket(s):
    return "system.buckets." + s.name


def forward(s, rule="bucket.measurement"):
    step = s.steps[-1]
    cmd = step.command
    request = step.request
    require(request[cmd] == s.name, "only rewrite this time-series namespace")
    concern = "readConcern" if cmd == "listIndexes" else "writeConcern"
    request = {**request, cmd: bucket(s), FLAG: True, concern: {}}
    s.steps[-1] = replace(step, request=request, on_member=True, rules=(*step.rules, rule))


def finish(s):
    s.find()
    return replace(s.finish(), profile=replica.ROUTER)


def write(cmd):
    s = series(cmd.lower())
    s.insert(ROWS)
    if cmd == "update":
        s.update({"meta": "red"}, {"$set": {"meta": "orange"}})
    if cmd == "delete":
        s.delete({"time": ROWS[1]["time"]}, many=False)
    if cmd == "findAndModify":
        victim = s.rows.pop()
        s.step("bucket.remove", {"findAndModify": s.name, "query": {"value": victim["value"]}, "remove": True},
               ok(value=victim, lastErrorObject=Contains({"n": Number(1, True)})))
    forward(s)
    return finish(s)


def indexed():
    s = series("index")
    index = {"name": "by_value", "key": {"value": 1}}
    s.step("bucket.index", {"createIndexes": s.name, "indexes": [index]}, ok())
    forward(s, "bucket.catalog")
    expected = [*s.default_indexes(), Contains(index)]
    s.step("bucket.index", {"listIndexes": s.name}, batch(s.cursor_namespace(), Bag(expected)))
    forward(s, "bucket.catalog")
    s.step("bucket.index", {"listIndexes": s.name}, batch("sensors." + s.name, Bag(expected)))
    s.step("bucket.index", {"dropIndexes": s.name, "index": index["name"]}, ok())
    forward(s, "bucket.catalog")
    s.indexes()
    return finish(s)


def bulk():
    s = series("bulk")
    b = Bulk("sensors", (s.name,))
    b.issue([{"insert": 0, "document": doc} for doc in ROWS], sequences=False)
    step, = b.steps
    info = {"ns": "sensors." + bucket(s), FLAG: True}
    request = {**step.request, "nsInfo": [info], "writeConcern": {}}
    s.steps.append(replace(step, request=request, on_member=True, rules=(*step.rules, "bucket.bulk")))
    s.rows = list(ROWS)
    return finish(s)


def invalid(cmd, member):
    s = series(cmd + ("_unrewritten" if member else "_router"))
    s.insert(ROWS)
    request = {cmd: s.name if member else bucket(s), FLAG: True}
    if cmd == "insert":
        request["documents"] = [{**ROWS[0], "time": Millis(5000)}]
    else:
        request["deletes"] = [{"q": {"meta": "red"}, "limit": 0}]
    if member:
        request["writeConcern"] = {}
    code = 5916400 if member else 5916401
    s.steps.append(Step(("wire.frame", "wire.body", "bucket.scope"), {**request, "$db": "sensors"},
                        OneOf((fail(code), fail(7934201))), on_member=member))
    return finish(s)


def field_types(plan):
    from . import declared_booleans, declared_catalog
    steps = []
    for s in plan.steps:
        if s.on_member and s.command in ("insert", "update", "delete", "findAndModify", "bulkWrite"):
            path = "nsInfo[]." + FLAG if s.command == "bulkWrite" else FLAG
            for bad in declared_booleans.errors(s, path, rule="declaration.bucket_flag"):
                steps.append(replace(bad, on_member=True))
        elif s.on_member and s.command == "dropIndexes":
            bad = declared_catalog.rejected(s, FLAG, "declaration.bucket_index")
            # A rejected drop leaves the logical index visible through the router.
            listing = steps[-1]
            require(listing.command == "listIndexes" and not listing.on_member, "logical index inventory")
            steps.extend((replace(bad, on_member=True), listing))
        steps.append(s)
    return replace(plan, steps=tuple(steps))


def histories():
    for cmd in ("insert", "update", "delete", "findAndModify"):
        yield field_types(write(cmd))
    yield field_types(indexed())
    yield field_types(bulk())
    for cmd in ("insert", "delete"):
        for member in (False, True):
            yield invalid(cmd, member)
