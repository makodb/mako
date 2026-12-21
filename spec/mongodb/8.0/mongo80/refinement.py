"""Routed index support and refinement. Preserve field order in both directions."""

from copy import deepcopy
from dataclasses import replace

from . import replica
from .client import simple_commands
from .histories import read_all
from .placement import HASH, RANGE, WIRE, Placement
from .routing import admin
from .terms import IfPresent, Number, OrderedDocument, ShardResult, Step, fail, ok, require


EXTENDED = {"code": 1, "v": 1}
HASH_SUFFIX = {"code": 1, "v": "hashed"}
PARTIAL = {"v": {"$gte": 0}}


def prefix(key, index):
    return list(index.items())[:len(key)] == list(key.items())


def valid(key):
    require(type(key) is dict and key and set(key) <= {"code", "v", "_id"}, "modeled fields")
    require(all((type(v) is int and v == 1) or v == "hashed" for v in key.values())
            and list(key.values()).count("hashed") <= 1, "ascending or one hashed field")


def support(index, key):
    return (prefix(key, index["key"]) and "partialFilterExpression" not in index
            and not index.get("sparse") and not index.get("hidden"))


class Refinement(Placement):
    def __init__(self, label):
        super().__init__("refine_" + label)
        self.index()
        self.shard()
        self.insert((1, 5), (2, 5), (3, 10))

    @property
    def catalog(self):
        return self.m.state.catalog.indexes

    def build(self, name, key, **options):
        valid(key)
        require(type(name) is str and name and name not in self.catalog, "new index name")
        require(all(list(key.items()) != list(index["key"].items()) for index in self.catalog.values()),
                "distinct ordered index keys")
        require(not options or len(options) == 1 and (options.get("sparse") is True
                or options.get("unique") is True or options.get("partialFilterExpression") == PARTIAL),
                "one modeled option")
        definition = {"key": deepcopy(key), "name": name, **deepcopy(options)}
        command = {"createIndexes": self.c, "indexes": [definition], "$db": self.db}
        if options.get("unique"):
            require(not prefix(self.key, key) and "_id" not in key and "hashed" not in key.values(),
                    "only incompatible ranged uniqueness")
            require(len({tuple(d[k] for k in key) for d in self.m.state.data.values()}) == len(self.m.state.data),
                    "avoid an unrelated duplicate")
            self.m.steps.append(Step((*WIRE, "refine.unique"), command, fail()))
            return
        before = len(self.catalog)
        self.catalog[name] = definition
        payload = ok(numIndexesBefore=IfPresent(Number(before, True)),
                     numIndexesAfter=IfPresent(Number(before + 1, True)),
                     createdCollectionAutomatically=IfPresent(False))
        result = ok(raw=ShardResult(replica.MEMBER, payload))
        self.m.steps.append(Step((*WIRE, "refine.build"), command, result))

    def refine(self, requested):
        valid(requested)
        require(self.key == RANGE and len(requested) > 1, "extend the initial range key")
        command = {"refineCollectionShardKey": self.ns, "key": deepcopy(requested)}
        indexes = [index for index in self.catalog.values() if prefix(requested, index["key"])]
        if not prefix(self.key, requested):
            require(indexes, "isolate the suffix requirement")
            rule = "refine.prefix"
        elif not indexes:
            rule = "refine.missing"
        elif not any(support(index, requested) for index in indexes):
            require(all(index.get("sparse") or "partialFilterExpression" in index for index in indexes),
                    "only filtered candidates")
            rule = "refine.filtered"
        else:
            self.key = deepcopy(requested)
            self.m.steps.append(admin("refine.extend", command, ok()))
            return
        self.m.steps.append(admin(rule, command, fail()))

    def protect(self, name, *, hide=False):
        require(name in self.catalog and name != "_id_" and "hashed" not in self.key.values(),
                "named secondary index for a range key")
        choices = [other for other, index in self.catalog.items() if support(index, self.key)]
        require(choices, "a supporting index must exist")
        if hide:
            require(choices == [name], "hide only the last supporting index")
            body = {"collMod": self.c, "index": {"name": name, "hidden": True}}
        else:
            body = {"dropIndexes": self.c, "index": name}
        if choices == [name]:
            rule, result = "refine.last", fail()
        else:
            del self.catalog[name]
            rule, result = "refine.drop", ok()
        self.m.steps.append(Step((*WIRE, rule), {**body, "$db": self.db}, result))
        self.indexes()


def finish(p):
    p.indexes()
    p.distribution()
    read_all(p.m)
    return p.finish()


def success(label, key, support_key, *, negative=True):
    p = Refinement(label)
    p.build("candidate", support_key)
    p.refine(key)
    p.indexes()
    if negative and key == EXTENDED:
        # The prior code-only index ceases to support the refined key.
        p.protect("candidate")
        p.protect("candidate", hide=True)
    if key == EXTENDED:
        p.protect("support")
    p.insert((4, 15))
    return finish(p)


def drop_hashed(label="drop_hashed"):
    p = Placement("refine_" + label)
    p.index()
    p.shard(HASH)
    p.insert((1, 5), (2, 7))
    p.m.steps.append(admin("refine.pause", {"balancerStop": 1}, ok()))
    p.distribution()
    p.indexes()
    p.m.steps.append(Step((*WIRE, "refine.hashed_drop"),
                          {"dropIndexes": p.c, "index": HASH, "$db": p.db}, ok()))
    del p.m.state.catalog.indexes["auto"]
    p.indexes()
    p.m.steps.append(admin("refine.resume", {"balancerStart": 1}, ok()))
    p.insert((3, 8))
    return finish(p)


def histories():
    yield success("exact", EXTENDED, EXTENDED)
    yield success("longer", EXTENDED, {**EXTENDED, "_id": 1})
    yield success("hashed", HASH_SUFFIX, HASH_SUFFIX)
    yield drop_hashed()

    p = Refinement("protect")
    p.protect("support")
    p.protect("support", hide=True)
    p.build("candidate", EXTENDED)
    p.protect("support")
    p.refine(EXTENDED)
    yield finish(p)

    for label, options in (("missing", {}), ("sparse", {"sparse": True}),
                           ("partial", {"partialFilterExpression": PARTIAL})):
        p = Refinement(label)
        if options:
            p.build("filtered", EXTENDED, **options)
        p.refine(EXTENDED)
        p.protect("support")
        yield finish(p)

    p = Refinement("order")
    reversed_key = {"v": 1, "code": 1}
    p.build("reverse", reversed_key)
    p.refine(reversed_key)
    p.refine(EXTENDED)
    p.protect("support")
    p.build("forward", EXTENDED)
    p.refine(EXTENDED)
    p.protect("forward")
    yield finish(p)

    p = Refinement("uniqueness")
    p.build("incompatible", {"v": 1}, unique=True)
    p.build("reversed", {"v": 1, "code": 1}, unique=True)
    p.build("supported", EXTENDED)
    p.refine(EXTENDED)
    p.build("missing_prefix", {"v": 1}, unique=True)
    yield finish(p)


def ordered_keys(call):
    if call.command not in ("createIndexes", "refineCollectionShardKey", "reshardCollection", "shardCollection"):
        return call
    # The input command remains ordinary BSON. Apply order only to the
    # independently monitored command-started event.
    expected = deepcopy(call.expect)
    body = expected.fields["events"][0]["command"].fields
    for spec in body.get("indexes", [body]):
        spec["key"] = OrderedDocument(spec["key"])
    return replace(call, expect=expected)


def clients():
    for h in (success("client", EXTENDED, EXTENDED, negative=False), drop_hashed("client_hashed")):
        plan = simple_commands(h.name, "client.refinement", h.steps)
        yield replace(plan, profile=replica.ROUTER, steps=tuple(map(ordered_keys, plan.steps)))
