"""Shard admission and single-shard invariants over private application namespaces."""

from dataclasses import replace

from . import metadata_checks, replica
from .model import Model
from .routing import SHARD, WIRE, admin
from .statistics import octets
from .terms import (Bag, Bind, Contains, History, IfPresent, Kind, Long, Metric, Number, OneOf,
                    OrderedDocument, Ref, SourceReview, Step, fail, ok, require)


DEFAULT_SIZE = 128
SIMPLE = {"locale": "simple"}
RANGE = {"code": 1}
HASH = {"code": "hashed"}


def cursor(batch, ns=Kind.NONEMPTY):
    return ok(cursor=Contains({"id": Long(0), "ns": ns, "firstBatch": batch}))


def sized(step, public, size):
    """Keep the manual's integer encoding separate from the IDL numeric value."""
    require(step.command == "balancerCollectionStatus" and not step.review
            and step.expect.fields["chunkSize"] == Number(size), "numeric range size")
    return replace(step, review=SourceReview(public, Contains({"chunkSize": Number(size, True)})))


def compliance(namespace, size):
    fields = ok(chunkSize=Number(size), balancerCompliant=True)
    step = admin("placement.status", {"balancerCollectionStatus": namespace},
                 replace(fields, absent=(*fields.absent, "firstComplianceViolation")))
    return sized(step, "placement.compliant", size)


def consistency(namespace, database, name=1, **options):
    db, collection = namespace.split(".", 1)
    require((database, name) in (("admin", 1), (db, 1), (db, collection)), "scope contains the sharded namespace")
    request = {"checkMetadataConsistency": name, **options, "$db": database}
    rows = metadata_checks.findings(metadata_checks.healthy(namespace))
    return Step((*WIRE, "placement.consistent"), request, cursor(rows))


class Placement:
    def __init__(self, label, *, collated=False):
        self.m = Model("place_" + label, "items", "catalog_route_" + label)
        self.db, self.c = self.m.database, self.m.collection
        self.ns = self.db + "." + self.c
        self.key = None
        self.presplit_index = None
        self.size = DEFAULT_SIZE
        self.balancing = self.migratable = self.auto_merge = True
        self.collated = collated
        spec = {"collation": {"locale": "fr", "strength": 2}} if collated else {}
        self.m.issue({"create": self.c, **spec})

    def finish(self):
        return replace(self.m.finish(), profile=replica.ROUTER)

    def insert(self, *pairs):
        docs = [{"_id": i, "code": code, "v": i * 10} for i, code in pairs]
        self.m.issue({"insert": self.c, "documents": docs})

    def index(self, *, unique=False):
        spec = {"key": RANGE, "name": "support"}
        if unique:
            spec["unique"] = True
        if self.collated:
            spec["collation"] = SIMPLE
        self.m.issue({"createIndexes": self.c, "indexes": [spec]})

    def shard(self, key=RANGE, *, unique=None, simple=False, presplit=None):
        require(self.key is None and key in (RANGE, HASH), "fresh collection and one shard key")
        require(all(flag is None or type(flag) is bool for flag in (unique, presplit)), "boolean options")
        command = {"shardCollection": self.ns, "key": key}
        if unique is not None:
            command["unique"] = unique
        if simple:
            command["collation"] = SIMPLE
        if presplit is not None:
            command["presplitHashedZones"] = presplit
        catalog = self.m.state.catalog
        support = next((index for index in catalog.indexes.values()
                        if index["key"] == key and index.get("collation", SIMPLE) == SIMPLE), None)
        reason = None
        if unique and key == HASH:
            reason = "placement.hashed_unique"
        elif presplit:
            reason = "placement.no_zones"
            if not support and not self.m.state.data:
                self.presplit_index = key
        elif self.collated and not simple:
            reason = "placement.collation"
        elif self.m.state.data and support is None:
            reason = "placement.required"
        elif unique and support and not support.get("unique"):
            require(self.m.state.data, "populated non-unique index")
            reason = "placement.unique_index"
        if reason:
            missing = 31387 if reason == "placement.no_zones" and key == HASH else None
            self.m.steps.append(admin(reason, command, fail(missing)))
            return
        if not support:
            # Symbolic catalog key only. The server can choose the index name.
            catalog.indexes["auto"] = {"key": key, "unique": bool(unique), "collation": SIMPLE}
        self.key = key
        rule = "placement.existing" if support else "placement.automatic"
        self.m.steps.append(admin(rule, command, ok()))

    def indexes(self, stats=False):
        expected = []
        for index in self.m.state.catalog.indexes.values():
            name = index.get("name", Kind.NONEMPTY)
            key = index["key"]
            pattern = {"name": name, "key": OrderedDocument(key) if len(key) > 1 else key}
            if index["key"] != {"_id": 1}:
                pattern["unique"] = True if index.get("unique") else IfPresent(False)
            for option in ("hidden", "sparse", "partialFilterExpression"):
                if option in index:
                    pattern[option] = index[option]
            absent = tuple(option for option in ("hidden", "partialFilterExpression") if option not in index)
            if stats:
                accesses = Contains({"ops": Kind.NONNEGATIVE, "since": Kind.WALL_TIME})
                pattern = {"name": name, "key": pattern["key"], "spec": Contains(pattern, absent), "shard": SHARD,
                           "host": Kind.NONEMPTY, "accesses": accesses}
            expected.append(Contains(pattern, () if stats else absent))
        if stats:
            request = {"aggregate": self.c, "pipeline": [{"$indexStats": {}}], "cursor": {}, "$db": self.db}
            rule = "placement.usage"
        else:
            request = {"listIndexes": self.c, "$db": self.db}
            rule = "placement.indexes"
        reply = cursor(Bag(expected), self.ns)
        review = None
        if self.presplit_index and self.key != self.presplit_index:
            require(not stats, "list indexes after rejected presplit")
            # The manual places automatic index creation before sharding. It
            # does not specify the ordering relative to zone validation.
            possible = Contains({"name": Kind.NONEMPTY, "key": self.presplit_index, "unique": IfPresent(False)})
            early = cursor(Bag([*expected, possible]), self.ns)
            review = SourceReview("placement.rollback", reply)
            # A later successful range shard guarantees the range index in
            # both cases. A hashed prerequisite remains distinguishable.
            agreement = "presplit_index" if self.presplit_index == HASH else None
            reply = OneOf((reply, early), agreement=agreement)
            rule = "placement.prerequisite"
        self.m.steps.append(Step((*WIRE, rule), request, reply, review=review))

    def distribution(self):
        require(self.key is not None, "sharded collection")
        stages = [{"$shardedDataDistribution": {}}, {"$match": {"ns": self.ns}}]
        size = sum(octets(row) for row in self.m.state.data.values())
        stats = Contains({"shardName": SHARD, "numOwnedDocuments": Number(len(self.m.state.data), True),
                          "numOrphanedDocs": Number(0, True),
                          "ownedSizeBytes": Number(size, True),
                          "orphanedSizeBytes": Number(0, True)})
        rows = [Contains({"ns": self.ns, "shards": [stats]})]
        step = admin("placement.distribution", {"aggregate": 1, "pipeline": stages, "cursor": {}}, cursor(rows))
        self.m.steps.append(replace(step, rules=(*step.rules, "stats.bson")))

    def eligible(self):
        """Eligible to participate in a new round when cluster balancing is enabled."""
        return self.key is not None and self.balancing and self.migratable

    def migrations(self, allowed):
        require(self.key and type(allowed) is bool, "explicit migration switch on a sharded collection")
        self.migratable = allowed
        command = {"setAllowMigrations": self.ns, "allowMigrations": allowed}
        self.m.steps.append(admin("placement.migrations", command, ok()))

    def statistics(self, count=False):
        options = {"count": {}} if count else {}
        request = {"aggregate": self.c, "pipeline": [{"$collStats": options}], "cursor": {}, "$db": self.db}
        fields = {"ns": self.ns, "shard": SHARD, "host": Kind.NONEMPTY, "localTime": Kind.WALL_TIME}
        if count:
            # Metadata-based counts on a sharded collection can be approximate.
            fields["count"] = Kind.NONNEGATIVE
        row = Contains(fields, () if count else ("count",))
        self.m.steps.append(Step((*WIRE, "placement.stats"), request, cursor([row], self.ns)))

    def configure(self, **opts):
        self.set_options(**opts)
        self.m.steps.append(compliance(self.ns, self.size))

    def set_options(self, **opts):
        require(self.key and opts and not set(opts) - {"chunkSize", "defragmentCollection",
                                                      "enableAutoMerger", "enableBalancing"},
                "known options on a sharded namespace")
        for key, value in opts.items():
            if key == "chunkSize":
                require(type(value) is int and value in (0, 256, 512), "bounded chunk size or reset")
            else:
                require(type(value) is bool and not (key == "defragmentCollection" and value),
                        "boolean flag without starting defragmentation")
        self.m.steps.append(admin("placement.configure", {"configureCollectionBalancing": self.ns, **opts}, ok()))
        if "chunkSize" in opts:
            self.size = opts["chunkSize"] or DEFAULT_SIZE
        self.balancing = opts.get("enableBalancing", self.balancing)
        self.auto_merge = opts.get("enableAutoMerger", self.auto_merge)


def balancer():
    steps = []
    previous = None
    for i, enable in enumerate((False, True, False, True)):
        name = "balancerStart" if enable else "balancerStop"
        command = {name: 1}
        if i >= 2:
            command["maxTimeMS"] = 60000
        steps.append(admin("balance.toggle", command, ok()))
        rounds = Bind("rounds" + str(i), Metric(previous) if previous else Kind.NONNEGATIVE)
        expected = ok(mode="full" if enable else "off", inBalancerRound=Kind.BOOLEAN, numBalancerRounds=rounds)
        steps.append(admin("balance.status", {"balancerStatus": 1}, expected))
        previous = Ref(rounds.name)
    return History("placement_balancer", tuple(steps), replica.ROUTER)
