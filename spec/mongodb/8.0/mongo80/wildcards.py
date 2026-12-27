"""Bounded standalone projection and signature rules for wildcard indexes."""

from dataclasses import replace

from .catalog_client import CatalogClient
from .model import Model
from .terms import Bag, Contains, Long, Number, OrderedDocument, Step, fail, ok, require


def index(name, projection=None, key=None, **options):
    spec = {"key": key if key is not None else {"$**": 1}, "name": name, **options}
    if projection is not None:
        spec["wildcardProjection"] = projection
    return spec


def selection(projection):
    require(type(projection) is dict and projection, "nonempty projected paths")
    require(all(type(value) in (int, bool) and value in (0, 1) for value in projection.values()),
            "boolean or integer wildcard modes")
    paths = list(projection)
    require(all(field and not field.startswith("$") and all(field.split(".")) for field in paths)
            and not any(a.startswith(b + ".") for a in paths for b in paths), "disjoint dotted paths")
    modes = {bool(flag) for path, flag in projection.items() if path != "_id"}
    return None if len(modes) > 1 else next(iter(modes), bool(projection.get("_id")))


def accepts(spec):
    key = spec["key"]
    require(set(spec) <= {"name", "key", "wildcardProjection", "unique", "expireAfterSeconds"}
            and key and all(type(v) is int and v in (-1, 1) for v in key.values()), "wildcard index domain")
    wild = [field for field in key if field == "$**" or field.endswith(".$**")]
    if len(wild) != 1 or spec.get("unique") or "expireAfterSeconds" in spec:
        return False
    if "wildcardProjection" not in spec:
        require(len(key) == 1, "only projected compound keys")
        return True
    p = spec["wildcardProjection"]
    if not p or wild != ["$**"]:
        return False
    mode = selection(p)
    if mode is None:
        return False
    regular = set(key) - {"$**"}
    require(all("." not in term for term in regular), "regular top-level terms")
    if mode:
        return not any(k.split(".")[0] in regular and value for k, value in p.items())
    return all(term in p and not p[term] for term in regular)


def covers(spec, path):
    require(accepts(spec) and list(spec["key"]) == ["$**"] and path != "_id", "one projected wildcard key")
    p = spec["wildcardProjection"]
    for prefix, value in p.items():
        if prefix == path or path.startswith(prefix + "."):
            return bool(value)
    return not selection(p)


def entries(specs):
    rows = [Contains({"name": "_id_", "key": {"_id": 1}}, ("ns",))]
    for spec in specs:
        row = {**spec, "key": OrderedDocument(spec["key"])}
        if "wildcardProjection" in row:
            row["wildcardProjection"] = OrderedDocument(row["wildcardProjection"])
        rows.append(Contains(row, ("ns",)))
    return Bag(rows)


class Inventory:
    def __init__(self, name, docs):
        self.m = Model("wildcard_" + name, "products", "catalog_wildcard_" + name)
        self.m.issue({"insert": self.m.collection, "documents": docs})
        self.indexes = {}

    def send(self, command, expect, *rules):
        cmd = {**command, "$db": self.m.database}
        self.m.steps.append(Step(("wire.body", "wire.frame", *rules), cmd, expect))

    def catalog(self):
        ns = self.m.database + "." + self.m.collection
        cursor = Contains({"ns": ns, "id": Long(0), "firstBatch": entries(self.indexes.values())})
        self.send({"listIndexes": self.m.collection}, ok(cursor=cursor), "wildcard.list")

    def build(self, spec, rule):
        count = len(self.indexes) + 1
        result = fail()
        if accepts(spec):
            name = spec["name"]
            for other in self.indexes.values():
                if other["name"] == name:
                    require(other == spec, "identical repeat")
                else:
                    require(set(other["wildcardProjection"]).isdisjoint(spec["wildcardProjection"]),
                            "disjoint signatures")
            self.indexes[name] = spec
            result = ok(numIndexesBefore=Number(count, True), numIndexesAfter=Number(1 + len(self.indexes), True))
        self.send({"createIndexes": self.m.collection, "indexes": [spec]}, result, rule)
        self.catalog()

    def drop(self, name):
        del self.indexes[name]
        self.send({"dropIndexes": self.m.collection, "index": name}, ok(), "catalog.drop_index")
        self.catalog()

    def lookup(self, selector, name=None):
        field, = selector
        q = {"find": self.m.collection, "filter": selector}
        if name is not None:
            if name not in self.indexes:
                self.send({**q, "hint": name}, fail(), "wildcard.read")
                return
            require(covers(self.indexes[name], field), "field supported by wildcard projection")
        self.m.issue(q)
        read = self.m.steps[-1]
        hint = {"hint": name} if name else {}
        self.m.steps[-1] = replace(read, rules=(*read.rules, "wildcard.read"), request={**read.request, **hint})

    def recover(self):
        self.m.issue({"fsync": 1, "lock": False})
        self.m.issue({"find": self.m.collection, "sort": {"_id": 1}}, reopen_before=True)
        self.catalog()

def products(vector, include, reopen=False):
    docs = [{"_id": i, **row} for i, row in enumerate(vector["products"], 1)]
    inv = Inventory("restart" if reopen else "included" if include else "excluded", docs)
    projection = vector["projections"][0 if include else 1]
    inv.build(index("attributes", projection), "wildcard.selection")
    if reopen:
        inv.recover()
    height, color, other = vector["queries"]
    inv.lookup(height, "attributes")
    inv.lookup(color, "attributes")
    inv.lookup(other if include else {"attributes.memory": "8GB"})
    inv.drop("attributes")
    inv.lookup(color, "attributes")
    inv.lookup(color)
    return inv.m.finish()


def books():
    return [index("authorWildcard", {"author.name": 1, "author.website": 1}),
            index("publisherWildcard", {"publisher.name": 1})]


def signatures():
    inv = Inventory("signatures", [{"_id": 1, "author": {"name": "Ann"}, "publisher": {"name": "Press"}}])
    a, b = books()
    for spec in (a, b, a):
        inv.build(spec, "wildcard.signature")
    inv.lookup({"author.name": "Ann"}, a["name"])
    inv.drop(a["name"])
    inv.lookup({"publisher.name": "Press"}, b["name"])
    return inv.m.finish()


def single():
    return [
        (True, index("booleans", {"attributes.color": True, "item": True})),
        (True, index("omit_id", {"attributes": 1, "_id": 0})),
        (True, index("with_id", {"attributes": 0, "_id": 1})),
        (False, index("mixed", {"attributes": 0, "users": 1})),
        (False, index("subfield", {"attributes.color": 1}, {"attributes.$**": 1})),
        (False, index("ordinary", {"item": 1}, {"price": 1})),
    ]


def compound():
    k = {"userId": 1, "$**": 1}
    pair = {"userId": 1, "category": 1, "$**": 1}
    return [
        (True, index("include", {"preferences": 1}, k)),
        (True, index("id", {"_id": 0}, {"_id": 1, "$**": 1})),
        (True, index("exclude", {"userId": 0, "category": 0}, pair)),
        (True, index("suffix", {"_id": 0, "attributes": 1}, {"$**": 1, "category": 1})),
        (False, index("repeated", None, {"a.$**": 1, "b.$**": 1})),
        (False, index("empty", {}, k)),
        (False, index("overlap", {"userId": 1}, k)),
        (False, index("id_only", {"_id": 0}, k)),
        (False, index("partial", {"userId": 0}, pair)),
        (False, index("mix", {"category": 1, "features": 0}, k)),
    ]

def histories(vector):
    yield products(vector, True)
    yield products(vector, False)
    yield signatures()
    properties = [(True, index("reverse", key={"$**": -1})), (False, index("unique", unique=True)),
                  (False, index("expiry", expireAfterSeconds=3600))]
    for rule, cases in (("selection", single()), ("property", properties), ("compound", compound())):
        for valid, spec in cases:
            inv = Inventory(rule + "_" + spec["name"], [{"_id": 1, "item": "milk", "userId": 2, "category": 3}])
            require(accepts(spec) is valid, "documented wildcard case")
            inv.build(spec, "wildcard." + rule)
            yield inv.m.finish()


def client():
    c = CatalogClient("projected_wildcard")
    c.insert([{"_id": 1, "author": {"name": "Ann"}, "publisher": {"name": "Press"}}])
    specs = books()
    models = [{"keys": s["key"], "options": {k: v for k, v in s.items() if k != "key"}} for s in specs]
    c.record("collection_create_indexes_with_opts", "client.wildcard",
             {"createIndexes": c.collection, "indexes": specs}, args={"models": models},
             reply=ok(numIndexesBefore=Number(1, True), numIndexesAfter=Number(3, True)))
    c.record("collection_find_indexes_with_opts", "client.wildcard",
             {"listIndexes": c.collection, "cursor": {}}, rows=entries(specs))
    return c.finish()
