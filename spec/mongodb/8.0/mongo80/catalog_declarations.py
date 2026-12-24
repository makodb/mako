"""Versioned catalog options, cursor shapes and unique index state transitions."""

from dataclasses import dataclass, field

from . import clustered
from .placement import cursor
from .terms import Bag, Bind, Contains, History, Kind, Long, Number, Ref, Step, fail, ok

SUITE = "catalog-declarations"
NAME = "records"
PRIMARY = {"key": {"_id": 1}, "name": "_id_"}
SECOND = {"key": {"score": 1}, "name": "by_score"}
FRENCH = {"locale": "fr_CA", "caseLevel": False, "caseFirst": "off", "strength": 3,
          "numericOrdering": False, "alternate": "non-ignorable", "maxVariable": "punct",
          "normalization": False, "backwards": True, "version": "57.1"}
INVALID = Contains({"ok": Number(0), "errmsg": Kind.NONEMPTY, "code": Kind.INTEGER}, ("cursor",))


def index(spec=PRIMARY, *, absent=(), **fields):
    return Contains({"v": 2, **spec, **fields}, ("ns", *absent))


@dataclass
class Catalog:
    label: str
    local: bool = False
    steps: list = field(default_factory=list)

    @property
    def db(self):
        return "local" if self.local else "catalog_decl_" + self.label

    def add(self, rule, request, reply):
        rules = ("wire.frame", "wire.body", "declaration." + rule)
        self.steps.append(Step(rules, {**request, "$db": self.db}, reply))

    def create(self, rule, **fields):
        self.add(rule, {"create": NAME, **fields}, ok())

    def metadata(self, *, exists=True, absent=(), **fields):
        entry = Contains({"type": "collection", "name": NAME, **fields}, absent)
        self.add("catalog", {"listCollections": 1, "filter": {"name": NAME}},
                 cursor([entry] if exists else [], self.db + ".$cmd.listCollections"))

    def indexes(self, rows, **opts):
        self.add("indexes", {"listIndexes": NAME, **opts}, cursor(Bag(rows), self.db + "." + NAME))

    def finish(self):
        return History("decl_" + self.label, tuple(self.steps))


def reject(label, code=None, **fields):
    c = Catalog("reject_" + label)
    c.add("invalid", {"create": NAME, **fields}, fail(code) if code else INVALID)
    c.metadata(exists=False)
    if label == "temp":
        for flag in (False, True):
            c.add("invalid", {"create": NAME, "temp": flag}, INVALID)
            c.metadata(exists=False)
    if label == "scalar":
        c.create("primary", idIndex=PRIMARY)
    elif label == "flags":
        c.create("flags", flags=0)
        c.metadata(options=Contains({}, ("flags", "temp")), idIndex=index())
    else:
        c.create("base")
    c.indexes([index()])
    return c.finish()


def primary(label, **opts):
    c = Catalog("primary_" + label, local=opts.get("autoIndexId") is False)
    c.create("primary", **opts)
    if opts.get("autoIndexId") is False:
        c.metadata(absent=("idIndex",))
        c.indexes([])
        for _ in range(2):
            c.add("primary", {"createIndexes": NAME, "indexes": [PRIMARY]}, ok())
            c.indexes([index()])
    elif "clusteredIndex" in opts:
        spec = opts["clusteredIndex"]
        c.metadata(options=Contains({"clusteredIndex": Contains(spec)}))
        c.indexes([index(spec, clustered=True)])
    else:
        spec = index(v=opts.get("idIndex", {}).get("v", 2))
        c.metadata(idIndex=spec)
        c.indexes([spec])
    return c.finish()


def no_flags():
    c = Catalog("flags_zero")
    c.create("flags", flags=0)
    c.metadata(options=Contains({}, ("flags", "temp")), idIndex=index())
    c.indexes([index()])
    return c.finish()


def collation(label, collation, effective):
    c = Catalog("collation_" + label)
    c.create("collation", collation=collation)
    extra = {"collation": effective} if effective else {}
    absent = () if effective else ("collation",)
    c.metadata(options=Contains(extra, absent))
    c.add("collation", {"createIndexes": NAME, "indexes": [SECOND]}, ok())
    c.indexes([index(spec, absent=absent, **extra) for spec in (PRIMARY, SECOND)])
    return c.finish()


def convert():
    c = Catalog("force_nonunique")
    c.create("base")
    key = {**SECOND, "unique": True}
    c.add("convert", {"createIndexes": NAME, "indexes": [key]}, ok())
    rows = [{"_id": i, "score": 6} for i in (1, 2)]
    c.add("convert", {"insert": NAME, "documents": rows[:1]}, ok(n=1))
    duplicate = {"insert": NAME, "documents": rows[1:]}
    item = Contains({"code": 11000, "index": 0, "errmsg": Kind.NONEMPTY})
    for enabled in (False, True):
        change = {"keyPattern": SECOND["key"], "forceNonUnique": enabled}
        c.add("convert", {"collMod": NAME, "index": change}, ok(forceNonUnique_new=True) if enabled else fail(2))
        c.indexes([index(), index(SECOND, absent=("unique", "prepareUnique")) if enabled else index(key)])
        rejected = Contains({"ok": Number(1), "writeErrors": [item], "n": 0}, ("writeConcernError",))
        c.add("convert", duplicate, ok(n=1) if enabled else rejected)
        read = {"find": NAME, "filter": {}, "sort": {"_id": 1}}
        c.add("convert", read, cursor(rows if enabled else rows[:1], c.db + "." + NAME))
    return c.finish()


def options():
    c = Catalog("ignore_unknown")
    c.create("base")
    extras = {**SECOND, "someField": "someValue"}
    cmd = {"createIndexes": NAME, "indexes": [extras], "v": 2, "returnOnStart": False}
    for opt, code in (({}, 197), ({"ignoreUnknownIndexOptions": False}, 197),
                      ({"ignoreUnknownIndexOptions": "invalid"}, 14)):
        c.add("ignore", {**cmd, **opt}, fail(code))
        c.indexes([index()])
    c.add("ignore", {**cmd, "ignoreUnknownIndexOptions": True}, ok(numIndexesBefore=1, numIndexesAfter=2))
    ready = [index(absent=("buildUUID",)), index(SECOND, absent=("someField", "buildUUID"))]
    c.indexes(ready)
    c.indexes(ready, includeBuildUUIDs=True, includeIndexBuildInfo=False)
    wrapped = [Contains({"spec": i}, ("indexBuildInfo", "buildUUID")) for i in ready]
    c.indexes(wrapped, includeIndexBuildInfo=True, includeBuildUUIDs=False)
    c.add("indexes", {"listIndexes": NAME, "includeBuildUUIDs": True, "includeIndexBuildInfo": True}, fail(72))
    c.indexes(ready)
    return c.finish()


def pages():
    c = Catalog("pages")
    c.create("base")
    c.add("base", {"create": "neighbor"}, ok())
    listing = {"listCollections": 1, "nameOnly": True}
    rows = Bag([{"name": name, "type": "collection"} for name in (NAME, "neighbor")])
    ns = c.db + ".$cmd.listCollections"
    for flag in (False, True, 1):
        c.add("pages", {**listing, "includePendingDrops": flag, "cursor": {"batchSize": Long(3)}},
              cursor(rows, ns))
    for flag in ("yes", {}):
        c.add("pages", {**listing, "includePendingDrops": flag}, fail(14))
    c.add("pages", {**listing, "includePendingDrops": False}, cursor(rows, ns))
    for size in (-1, "bad"):
        c.add("pages", {**listing, "cursor": {"batchSize": size}}, INVALID)
    c.add("pages", {**listing, "cursor": {"batchSize": 0}},
          ok(cursor=Contains({"id": Bind("listing", Kind.LIVE_CURSOR), "ns": ns, "firstBatch": []})))
    c.add("pages", {"getMore": Ref("listing", Kind.LIVE_CURSOR), "collection": "$cmd.listCollections",
                    "batchSize": 3}, ok(cursor=Contains({"id": Long(0), "ns": ns, "nextBatch": rows})))
    return c.finish()


def histories():
    for v in (1, 2):
        yield primary("v" + str(v), idIndex={**PRIMARY, "v": v})
    yield primary("default", idIndex=PRIMARY)
    yield primary("rename", idIndex={**PRIMARY, "name": "alias"})
    for flag in (True, False):
        yield primary("auto_" + str(int(flag)), autoIndexId=flag)
    cluster = {**clustered.BASE, "name": "index_on_id", "v": 2}
    yield primary("clustered", clusteredIndex=cluster)
    yield reject("clustered_version", 5979704, clusteredIndex={**cluster, "v": 12345})
    yield reject("clustered_auto", 6026501, clusteredIndex=cluster, autoIndexId=False)
    yield reject("view", 72, viewOn="source", idIndex=PRIMARY)
    yield reject("both", 72, autoIndexId=False, idIndex=PRIMARY)
    yield reject("replicated", autoIndexId=False)
    yield reject("scalar", 14, idIndex=1)
    yield reject("empty", 9, idIndex={})
    yield reject("wrong_key", 2, idIndex=SECOND)
    yield reject("sparse", 197, idIndex={**PRIMARY, "sparse": True})
    yield reject("flags", 14, flags="invalid")
    yield no_flags()
    yield reject("temp", 14, temp="invalid")
    yield reject("temp_true", temp=True)
    yield reject("temp_false", temp=False)
    yield collation("simple", {"locale": "simple"}, None)
    yield collation("defaults", {"locale": "fr_CA"}, FRENCH)
    yield collation("explicit", FRENCH, FRENCH)
    yield reject("version", 161, collation={"locale": "en", "version": "unknownVersion"})
    yield reject("locale", collation={"locale": "xx"})
    yield reject("strength", collation={"locale": "en", "strength": 99})
    yield convert()
    yield options()
    yield pages()
