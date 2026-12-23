"""Clustered collection declarations and their externally visible effects."""

from .catalog_client import CatalogClient
from .terms import (Bag, Bind, Contains, History, IfPresent, Kind, Long, Millis, Number, Ref,
                    SourceReview, Step, fail, ok, require)


BASE = {"key": {"_id": 1}, "unique": True}
SECONDARY = {"key": {"quantity": -1}, "name": "by_quantity"}
DB = "orders_db"


def valid(spec):
    require(set(spec) <= {"key", "unique", "name"}, "bounded clustered declaration")
    key = spec.get("key")
    return (key == BASE["key"] and type(key["_id"]) is int and spec.get("unique") is True
            and Kind.NONEMPTY.accepts(spec.get("name", "_id_")))


def definition(spec, name, index=False):
    result = {**BASE, "name": name, "v": Kind.INTEGER}
    require(valid(spec) and ("name" not in spec or name == spec["name"]), "preserve declared name")
    if index:
        result["clustered"] = True
        result["hidden"] = IfPresent(False)
    return Contains(result)


def batch(name, rows):
    return ok(cursor=Contains({"id": Long(0), "ns": DB + "." + name, "firstBatch": rows}))


class Collection:
    def __init__(self, name):
        self.name = name
        self.spec = None
        self.secondary = False
        self.rows = {}
        self.steps = []

    def finish(self):
        return History("clustered_" + self.name, tuple(self.steps))

    def send(self, command, result, *rules, reopen=False, review=None):
        self.steps.append(Step(("wire.frame", "wire.body", *rules), {**command, "$db": DB}, result,
                               reopen_before=reopen, review=review))

    def create(self, spec, capped=False, *, lifetime=None):
        require(self.spec is None, "fresh namespace")
        cmd = {"create": self.name, "clusteredIndex": spec}
        if capped:
            cmd.update(capped=True, size=1024 * 1024)
        if valid(spec) and not capped:
            self.spec = spec
        extra = ()
        if lifetime is not None:
            require(self.spec and type(lifetime) is int and 0 < lifetime < 2**31, "clustered TTL domain")
            cmd["expireAfterSeconds"] = lifetime
            extra = ("clustered.ttl",)
        self.send(cmd, ok() if self.spec else fail(), "clustered.create", *extra)

    def catalog(self):
        rows = []
        if self.spec:
            name = self.spec.get("name", Bind("cluster_name", Kind.NONEMPTY))
            opts = {"clusteredIndex": definition(self.spec, name)}
            rows.append(Contains({"name": self.name, "type": "collection", "options": Contains(opts)}))
        self.send({"listCollections": 1, "filter": {"name": self.name}},
                  batch("$cmd.listCollections", rows), "clustered.catalog")

    def indexes(self):
        name = self.spec.get("name", Ref("cluster_name", Kind.NONEMPTY))
        rows = [definition(self.spec, name, True)]
        if self.secondary:
            rows.append(Contains(SECONDARY))
        self.send({"listIndexes": self.name}, batch(self.name, Bag(rows)), "clustered.indexes")

    def stats(self):
        self.send({"collStats": self.name}, ok(nindexes=Number(1 + int(self.secondary), True)), "clustered.stats")

    def build(self, command):
        def counts(logical):
            return ok(numIndexesBefore=Number(int(self.secondary) + logical, True),
                      numIndexesAfter=Number(1 + logical, True))
        self.send(command, counts(0), "catalog.build", "clustered.physical",
                  review=SourceReview("clustered.count", counts(1)))

    def protect(self, *, count=True):
        name = self.spec["name"]
        self.send({"collMod": self.name, "index": {"name": name, "hidden": True}}, fail(), "clustered.fixed")
        self.send({"dropIndexes": self.name, "index": name}, fail(), "clustered.fixed")
        self.indexes()
        self.stats()
        build = {"createIndexes": self.name, "indexes": [SECONDARY]}
        if count:
            self.build(build)
        else:
            self.send(build, ok(), "clustered.secondary")
        self.secondary = True
        self.indexes()
        self.stats()
        if count:
            self.build(build)
        self.send({"dropIndexes": self.name, "index": SECONDARY["name"]}, ok(), "catalog.drop_index")
        self.secondary = False
        self.indexes()
        self.stats()

    def insert(self, documents, journal=False):
        require(self.spec and documents, "existing clustered collection")
        cmd = {"insert": self.name, "documents": documents}
        extra = ()
        if journal:
            cmd["writeConcern"] = {"w": 1, "j": True}
            extra = ("storage.journal", "write.ack")
        for i, row in enumerate(documents):
            key = row["_id"]
            require(type(key) in (int, Millis) and all(type(k) is type(key) for k in self.rows),
                    "homogeneous identifier domain")
            if key in self.rows:
                err = Contains({"index": Number(i, True), "code": Number(11000, True), "errmsg": Kind.NONEMPTY})
                self.send(cmd, Contains({"ok": Number(1), "n": Number(i, True), "writeErrors": [err]},
                                        ("writeConcernError",)), "clustered.write", "insert.ordered", *extra)
                return
            self.rows[key] = row
        self.send(cmd, ok(n=Number(len(documents), True)), "clustered.write", "insert.batch", *extra)

    def read(self, direction=1, *, scan=False, reopen=False):
        require(direction in (-1, 1), "scan direction")
        cmd = {"find": self.name, "filter": {}}
        if scan:
            cmd["hint"] = {"$natural": direction}
            result = Bag(list(self.rows.values()))
        else:
            cmd["sort"] = {"_id": direction}
            keys = sorted(self.rows, key=lambda k: k.value if type(k) is Millis else k, reverse=direction == -1)
            result = [self.rows[k] for k in keys]
        extra = ("storage.recover",) if reopen else ()
        self.send(cmd, batch(self.name, result), "clustered.read", *extra, reopen=reopen)


def products(reopen=False):
    c = Collection("products_recovered" if reopen else "products")
    c.create({**BASE, "name": "products clustered key"})
    c.insert([{"_id": i, "quantity": i * 4} for i in (3, 1, 2)], journal=reopen)
    c.read(reopen=reopen)
    c.catalog()
    c.indexes()
    c.insert([{"_id": 4, "quantity": 1}, {"_id": 2, "quantity": 100}, {"_id": 5, "quantity": 4}])
    c.read(-1)
    c.protect()
    c.read(scan=True)
    c.read(-1, scan=True)
    return c.finish()


def dated(vector):
    def decode(row):
        return {**row, "_id": Millis(row["_id"])}
    c = Collection("orders")
    c.create({**BASE, "name": "orders clustered key"})
    c.insert([decode(row) for row in vector["documents"]])
    limit = vector["bound"]
    rows = [row for stamp, row in c.rows.items() if stamp.value > limit]
    require(rows == [decode(vector["result"])] and Millis(limit) in c.rows, "strict published boundary")
    c.send({"find": c.name, "filter": {"_id": {"$gt": Millis(limit)}}},
           batch(c.name, rows), "clustered.dates")
    c.catalog()
    c.indexes()
    return c.finish()


def histories(dates):
    example, = dates
    yield dated(example)
    yield products()
    for name, counts in (("empty_build", True), ("catalog_only", False)):
        c = Collection(name)
        c.create({**BASE, "name": "orders clustered key"})
        c.protect(count=counts)
        yield c.finish()
    c = Collection("anonymous")
    c.create(BASE)
    c.catalog()
    c.indexes()
    yield c.finish()
    for name, spec in (("field", {**BASE, "key": {"product": 1}}),
                       ("descending", {**BASE, "key": {"_id": -1}}),
                       ("compound", {**BASE, "key": {"_id": 1, "v": 1}}),
                       ("absent_key", {"unique": True}),
                       ("absent_unique", {"key": {"_id": 1}}),
                       ("nonunique", {**BASE, "unique": False}), ("capped", BASE)):
        c = Collection("invalid_" + name)
        c.create(spec, capped=name == "capped")
        require(c.spec is None, "invalid clustered options")
        c.catalog()
        yield c.finish()

def clients(vectors):
    require([row["case"] for row in vectors] == [0, 1, 2] and [row["assertion"] for row in vectors] ==
            ["assertCollectionExists", "listCollections", "listIndexes"], "three driver cluster examples")
    for row in vectors:
        c = CatalogClient("clustered_" + str(row["case"]))
        name, fields = c.collection, row["fields"]
        require(valid(fields) and "name" in fields, "named clustered index")
        opts = {"clusteredIndex": fields}
        c.record("database_create_collection", "client.clustered_create", {"create": name}, name=name)
        c.record("collection_drop_with_opts", "client.clustered_create", {"drop": name})
        c.record("database_create_collection", "client.clustered_create", {"create": name, **opts},
                 args={"opts": opts}, name=name)
        if row["assertion"] == "assertCollectionExists":
            c.record("database_has_collection", "client.clustered_exists",
                     {"listCollections": 1, "filter": {"name": name}},
                     exists=True, errorCode=0, errorDomain=0, errorMessage="")
        elif row["assertion"] == "listCollections":
            query = {"filter": {"name": {"$eq": name}}}
            options = Contains({"clusteredIndex": definition(fields, fields["name"])})
            c.record("database_find_collections_with_opts", "client.clustered_list",
                     {"listCollections": 1, **query}, args={"opts": query},
                     rows=[Contains({"name": name, "options": options})])
        else:
            c.record("collection_find_indexes_with_opts", "client.clustered_indexes",
                     {"listIndexes": name, "cursor": {}}, rows=[definition(fields, fields["name"], True)])
        yield c.finish()
