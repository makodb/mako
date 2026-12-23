"""Process-local index filters and cached plans for small indexed shapes."""

from copy import deepcopy
from dataclasses import replace

from .catalog_options import base, definition
from .client import simple_commands
from .explain import explain
from .query import fields, simple
from .terms import Bag, Bind, Contains, Elements, IfPresent, Kind, Long, Number, OneOf, Ref, SourceReview, Step
from .terms import fail, ok, require

FRENCH = {"caseLevel": False, "caseFirst": "off", "strength": Number(3, True),
          "numericOrdering": False, "alternate": "non-ignorable", "maxVariable": "punct",
          "normalization": False, "backwards": False}


def key_of(shape):
    fields(shape, ["query"], ["sort", "projection", "collation"])
    query = shape["query"]
    require(type(query) is dict and 1 <= len(query) <= 2, "one or two predicates")
    predicates = []
    for name, value in query.items():
        operator = "$eq"
        if type(value) is dict:
            fields(value, ["$gt"])
            value = value["$gt"]
            operator = "$gt"
        require(type(value) is int, "integer predicate")
        predicates.append((simple(name), operator))
    sort, projection = shape.get("sort", {}), shape.get("projection", {})
    collation = shape.get("collation", {})
    require(type(sort) is dict and len(sort) <= 1 and all(
        simple(k) and type(v) is int and v in (-1, 1) for k, v in sort.items()), "one sort key")
    require(type(projection) is dict and all(
        simple(k) and type(v) is int and v == 1 for k, v in projection.items()), "inclusion projection")
    require(collation in ({}, {"locale": "fr"}), "fixed collation")
    return (tuple(sorted(predicates)), tuple(sort.items()), tuple(sorted(projection.items())),
            collation.get("locale"))


def listed(shape, indexes):
    # The clear-filter examples omit unset components. When present
    # these components must be empty documents.
    result = {"query": shape["query"], "indexes": Bag(indexes)}
    for name in ("projection", "sort", "collation"):
        result[name] = shape.get(name, IfPresent({}))
    if shape.get("collation"):
        result["collation"] = Contains({"locale": "fr", **{k: IfPresent(v) for k, v in FRENCH.items()}})
    return Contains(result)


class Cache:
    def __init__(self, name):
        self.model = base("cache_" + name)
        self.collection = self.model.collection
        self.model.issue({"createIndexes": self.collection, "indexes": [definition("x"), definition("y")]})
        self.filters = {}

    def add(self, rule, body, reply=None):
        request = {**deepcopy(body), "$db": self.model.database}
        self.model.steps.append(Step(("wire.frame", "wire.body", rule), request,
                                     ok() if reply is None else reply))

    def set(self, shape, indexes):
        require(type(indexes) is list and indexes, "nonempty filter list")
        require(all(type(i) is str and simple(i) for i in indexes)
                or all(type(i) is dict and len(i) == 1
                       and all(simple(k) and type(v) is int and v == 1 for k, v in i.items())
                       for i in indexes), "all names or all key patterns")
        key = key_of(shape)
        rule = "cache.replace" if key in self.filters else "cache.set"
        self.filters[key] = deepcopy((shape, indexes))
        self.add(rule, {"planCacheSetFilter": self.collection, **shape, "indexes": indexes,
                        "comment": {"shape": len(self.filters)}})

    def clear(self, shape=None, *, plans=False):
        if shape is not None:
            key = key_of(shape)
        if plans:
            rule, name = "cache.plans", "planCacheClear"
        else:
            name = "planCacheClearFilters"
            if shape is not None:
                rule = "cache.remove"
                self.filters.pop(key, None)
            else:
                rule = "cache.clear"
                self.filters.clear()
        self.add(rule, {name: self.collection, **(shape or {}), "comment": ["clear", plans]})

    def inventory(self, restart=False):
        filters = Bag([listed(*entry) for entry in self.filters.values()])
        self.add("cache.restart" if restart else "cache.list",
                 {"planCacheListFilters": self.collection, "comment": "inventory"}, ok(filters=filters))

    def reopen(self):
        m = self.model
        require(self.filters, "filters must be visible before restart")
        self.inventory()
        m.issue({"fsync": 1, "lock": False})
        m.issue({"find": self.collection, "sort": {"_id": 1}}, reopen_before=True)
        m.issue({"listIndexes": self.collection})
        self.filters.clear()
        self.inventory(restart=True)

    def explain(self, predicate):
        shape = {"query": predicate}
        selected = self.filters.get(key_of(shape))
        step = explain(self.model, {"find": self.collection, "filter": predicate}, "queryPlanner")
        planner = step.expect.fields["queryPlanner"]
        details = {**planner.fields, "indexFilterSet": selected is not None}
        rule = "cache.applies"
        if selected and selected[1] == ["missing"]:
            rule = "cache.scan"
            details["winningPlan"] = OneOf((Contains({"stage": "COLLSCAN"}, ("queryPlan",)),
                                            Contains({"queryPlan": Contains({"stage": "COLLSCAN"})})))
        expected = replace(step.expect, fields={**step.expect.fields, "queryPlanner": Contains(details)})
        self.model.steps.append(replace(step, rules=(*step.rules, rule), expect=expected))

    def empty(self):
        ns = self.model.database + "." + self.collection
        self.add("cache.empty", {"aggregate": self.collection, "pipeline": [{"$planCacheStats": {}}],
                                 "cursor": {}, "readConcern": {"level": "local"}},
                 ok(cursor=Contains({"id": Long(0), "ns": ns, "firstBatch": []})))

    def finish(self):
        return self.model.finish()


def lifecycle(name="filters", reopen=False):
    c = Cache(name)
    c.inventory()
    c.set({"query": {"x": 1}}, [{"x": 1}])
    c.inventory()
    c.set({"query": {"x": 2}}, ["by_y"])
    c.inventory()
    c.set({"query": {"x": {"$gt": 2}}}, ["by_x", "by_y"])
    c.set({"query": {"y": 20}}, [{"y": 1}, {"x": 1}])
    c.inventory()
    c.clear({"query": {"x": 9}}, plans=True)
    c.inventory()
    c.clear(plans=True)
    c.inventory()
    c.clear({"query": {"x": 3}})
    c.inventory()
    if reopen:
        c.reopen()
    else:
        c.clear()
        c.inventory()
    return c.finish()


def components():
    c = Cache("components")
    q = {"query": {"x": 1}}
    order = {"sort": {"y": -1}}
    selection = {"projection": {"y": 1}}
    locale = {"collation": {"locale": "fr"}}
    full = {**order, **selection, **locale}
    for opts in ({}, order, selection, locale, full):
        c.set({**q, **opts}, ["by_x"])
    c.inventory()
    q = {"query": {"x": 8}}
    c.clear({**q, **full}, plans=True)
    c.inventory()
    for opts in (full, locale, order, selection, {}):
        c.clear({**q, **opts})
        c.inventory()
    return c.finish()


def explain_filters():
    c = Cache("plans")
    c.empty()
    c.explain({"x": 2})
    c.set({"query": {"x": 1}}, ["by_x"])
    c.explain({"x": 3})
    c.explain({"y": 10})
    c.explain({"x": {"$gt": 3}})
    c.set({"query": {"x": 4}}, ["missing"])
    c.explain({"x": 3})
    c.clear({"query": {"x": 0}})
    c.explain({"x": 2})
    c.empty()
    c.clear(plans=True)
    c.empty()
    return c.finish()


def restrictions():
    c = Cache("limits")
    stats = {"$planCacheStats": {}}
    for rule, pipeline, rc in (
            ("cache.first", [{"$match": {}}, stats], "local"),
            ("cache.hosts", [{"$planCacheStats": {"allHosts": True}}], "local"),
            ("cache.concern", [stats], "majority"),
            ("cache.facet", [{"$facet": {"plans": [stats]}}], "local")):
        c.add(rule, {"aggregate": c.collection, "pipeline": pipeline, "cursor": {},
                     "readConcern": {"level": rc}}, fail())
    c.empty()
    return c.finish()


def entry(name, *, bind=False, inactive=False):
    def identity(field):
        label = name + "_" + field
        return Bind(label, Kind.HEX) if bind else Ref(label)

    # Both documented execution engines expose these common fields.
    shared = {"planCacheShapeHash": identity("shape"), "queryHash": Ref(name + "_shape"),
              "planCacheKey": identity("key"), "isActive": False if inactive else Kind.BOOLEAN,
              "indexFilterSet": False, "host": Kind.NONEMPTY, "works": Kind.COUNTER,
              "estimatedSizeBytes": Kind.NONNEGATIVE, "cachedPlan": Kind.DOCUMENT}
    versions = ("1", "2")
    return OneOf(tuple(Contains({"version": v, **shared}) for v in versions))


def populated():
    c = Cache("populated")
    m = c.model
    ns = m.database + "." + m.collection

    def query(predicate):
        m.issue({"find": m.collection, "filter": predicate})

    def inventory(rule, rows):
        body = {"aggregate": m.collection, "pipeline": [{"$planCacheStats": {}}], "cursor": {},
                "readConcern": {"level": "local"}}
        c.add(rule, body, ok(cursor=Contains({"id": Long(0), "ns": ns, "firstBatch": rows})))
        numeric = OneOf(tuple(Contains({"version": Number(v, True)}) for v in (1, 2)))
        check = ok(cursor=Contains({"firstBatch": Elements(numeric, minimum=1)}))
        step = m.steps[-1]
        m.steps[-1] = replace(step, rules=(*step.rules, "cache.version_tag"),
                              review=SourceReview("cache.version", check))

    first = {"x": 1, "y": 10}
    second = {"x": {"$gt": 1}, "y": 30}
    for name, predicate in (("exact", first), ("range", second)):
        query(predicate)
        inventory("cache.initial", [entry(name, bind=True, inactive=True)])
        query(predicate)
        inventory("cache.reuse", [entry(name)])
        c.clear(plans=True)
        c.empty()
    query(first)
    query(second)
    inventory("cache.distinct", Bag([entry("exact"), entry("range")]))
    c.clear({"query": {"x": 4, "y": 40}}, plans=True)
    inventory("cache.target", [entry("range")])
    m.issue({"createIndexes": m.collection, "indexes": [definition("z")]})
    c.empty()
    m.steps[-1] = replace(m.steps[-1], rules=(*m.steps[-1].rules, "cache.ddl"))
    return c.finish()


def histories():
    yield lifecycle()
    yield components()
    yield explain_filters()
    yield restrictions()
    yield populated()


def clients():
    yield simple_commands("cache", "client.cache", lifecycle("driver").steps)
