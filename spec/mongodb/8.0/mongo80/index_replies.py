"""Completed index specifications and reply-side catalog transitions."""

from dataclasses import dataclass, field, replace

from . import catalog_declarations as catalog, clustered
from .placement import cursor
from .terms import Bag, Bind, Contains, History, IfPresent, IndexSpecs, Kind, Number, OrderedDocument, Ref
from .terms import Step, ok, require

SUITE = "index-replies"
NAME = "products"
SECOND = {"key": {"score": 1}, "name": "by_score"}
PLAIN = catalog.index()
NT = Kind.NONEMPTY


@dataclass
class Case:
    label: str
    steps: list = field(default_factory=list)

    @property
    def db(self):
        return "index_reply_" + self.label

    @property
    def ns(self):
        return self.db + "." + NAME

    def add(self, rule, request, reply):
        rules = ("wire.frame", "wire.body", "idxreply." + rule)
        self.steps.append(Step(rules, {**request, "$db": self.db}, reply))

    def create(self, **opts):
        self.add("create", {"create": NAME, **opts}, ok(note=IfPresent(NT)))

    def build(self, specs, before, after, *, repeated=False):
        cmd = {"createIndexes": NAME, "indexes": specs}
        reply = ok(numIndexesBefore=before, numIndexesAfter=after)
        if repeated:
            reply = replace(reply, fields={**reply.fields, "note": NT})
        else:
            reply = replace(reply, absent=(*reply.absent, "note"))
        self.add("build", cmd, reply)

    def pair(self, *expected):
        handle = "specs_" + str(len(self.steps))
        request = {"listIndexes": NAME}
        plain = Bind(handle, Bag(list(expected)))
        wrapped = Bag([Contains({"spec": spec}, ("indexBuildInfo", "buildUUID")) for spec in expected])
        self.add("same", request, cursor(plain, self.ns))
        self.add("same", {**request, "includeIndexBuildInfo": True},
                 cursor(IndexSpecs(wrapped, Ref(handle)), self.ns))

    def finish(self):
        return History(self.db, tuple(self.steps))


def ready(label, definition, *, expected=None):
    c = Case(label)
    c.create()
    c.build([definition], 1, 2)
    spec = catalog.index(expected or definition)
    c.pair(PLAIN, spec)
    c.build([definition], 2, 2, repeated=True)
    c.pair(PLAIN, spec)
    return c.finish()


def prepare():
    c = Case("prepare")
    c.create()
    c.build([SECOND], 1, 2)
    before = False
    for after in (True, True, False, False):
        cmd = {"collMod": NAME, "index": {"name": SECOND["name"], "prepareUnique": after}}
        if before != after:
            reply = ok(prepareUnique_old=before, prepareUnique_new=after)
        else:
            reply = ok()
            reply = replace(reply, absent=(*reply.absent, "prepareUnique_old", "prepareUnique_new"))
        c.add("prepare", cmd, reply)
        spec = catalog.index(SECOND, prepareUnique=True) if after else catalog.index(SECOND, absent=("prepareUnique",))
        c.pair(PLAIN, spec)
        before = after
    return c.finish()


def removal():
    c = Case("removal")
    c.create()
    third = {"key": {"other": -1}, "name": "other"}
    c.build([SECOND, third], 1, 3)
    c.add("drop", {"dropIndexes": NAME, "index": "other"}, ok(nIndexesWas=3))
    c.pair(PLAIN, catalog.index(SECOND))
    c.add("drop", {"dropIndexes": NAME, "index": "*"}, ok(nIndexesWas=2, msg=NT))
    c.pair(PLAIN)
    c.build([SECOND], 1, 2)
    c.add("drop", {"drop": NAME}, ok(ns=c.ns, nIndexesWas=2, info=IfPresent(NT)))
    c.add("drop", {"listCollections": 1, "filter": {"name": NAME}}, cursor([], c.db + ".$cmd.listCollections"))
    return c.finish()


def implicit(profile="standalone"):
    """The first build creates the collection, the next adds one index."""
    require(profile in ("standalone", "replica"), "direct data-bearing endpoint")
    c = Case("implicit_" + profile)
    c.add("implicit", {"listCollections": 1, "filter": {"name": NAME}}, cursor([], c.db + ".$cmd.listCollections"))
    indexes = [PLAIN]
    for i, definition in enumerate((SECOND, {"key": {"other": 1}, "name": "by_other"})):
        request = {"createIndexes": NAME, "indexes": [definition]}
        reply = ok(numIndexesBefore=i + 1, numIndexesAfter=i + 2,
                   createdCollectionAutomatically=IfPresent(False) if i else True)
        c.add("implicit", request, replace(reply, absent=(*reply.absent, "note")))
        indexes.append(catalog.index(definition))
        c.pair(*indexes)
    c.build([SECOND], 3, 3, repeated=True)
    c.pair(*indexes)
    return replace(c.finish(), profile=profile)


def histories():
    yield implicit()
    yield implicit("replica")
    yield prepare()
    yield removal()
    c = Case("clustered")
    c.create(clusteredIndex=clustered.BASE)
    c.pair(clustered.definition(clustered.BASE, "_id_", index=True))
    yield c.finish()
    yield ready("basic", {**SECOND, "sparse": True, "unique": True, "hidden": True})
    yield ready("partial", {**SECOND, "partialFilterExpression": {"score": {"$gt": 0}}})
    yield ready("ttl", {**SECOND, "expireAfterSeconds": 3600})
    yield ready("locale", {**SECOND, "collation": {"locale": "fr_CA", "strength": 3}},
                expected={**SECOND, "collation": catalog.FRENCH})
    yield ready("legacy", {**SECOND, "background": True})
    yield ready("engine", {**SECOND, "storageEngine": {"wiredTiger": {"configString": "block_compressor=zlib"}}})
    yield ready("wildcard", {"key": {"$**": 1}, "name": "paths", "wildcardProjection": {"details": 1}})
    plane = {"key": {"xy": "2d"}, "name": "plane", "bits": 24, "min": -100, "max": 100}
    yield ready("plane", plane, expected={**plane, "min": -100.0, "max": 100.0})
    yield ready("sphere", {"key": {"loc": "2dsphere"}, "name": "sphere", "2dsphereIndexVersion": 3,
                           "coarsestIndexedLevel": 5, "finestIndexedLevel": 20})
    text = {"key": {"body": "text"}, "name": "words", "default_language": "none", "textIndexVersion": 3,
            "language_override": "lang", "weights": {"body": 2}}
    normalized = {**text, "key": OrderedDocument({"_fts": "text", "_ftsx": 1}), "weights": {"body": Number(2)}}
    yield ready("text", text, expected=normalized)
