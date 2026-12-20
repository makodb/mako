"""Collection-writing aggregation transitions and observations on two namespaces."""

from copy import deepcopy
from dataclasses import dataclass

from . import aggregation, merge, writes
from .model import Model
from .query import fields, simple
from .terms import Bag, Contains, History, Kind, Long, OneOf, SourceReview, Step, fail, ok, require


@dataclass(frozen=True)
class Effect:
    success: bool
    documents: dict
    exists: bool
    replaced: bool = False
    review: str = ""


def target(spec, database):
    if type(spec) is str:
        return database, simple(spec)
    fields(spec, ["db", "coll"])
    return simple(spec["db"]), simple(spec["coll"])


def evaluate(source, destination, documents, catalog, current, stages, options, rules):
    """Derive state before publishing any change to either collection."""
    require(source != destination and type(stages) is list and stages, "distinct output collection")
    require(all(type(s) is dict and len(s) == 1 for s in stages), "one stage per document")
    fields(options, [], ["let", "writeConcern", "readConcern", "bypassDocumentValidation"])
    if "writeConcern" in options:
        wc = options["writeConcern"]
        fields(wc, ["w"])
        require(type(wc["w"]) is int and wc["w"] == 1, "acknowledged output")
        rules.add("output.ack")
    bypass = options.get("bypassDocumentValidation", False)
    require(type(bypass) is bool, "boolean validation setting")
    if "bypassDocumentValidation" in options:
        rules.add("output.bypass")
    db = source[0]
    outputs = [(i, k, arg) for i, stage in enumerate(stages) for k, arg in stage.items()
               if k in ("$out", "$merge")]
    require(len(outputs) == 1, "one collection-writing stage")
    index, stage, arg = outputs[0]
    into = arg if stage == "$out" else merge.settings(arg)[0]["into"]
    require(target(into, db) == destination, "output must match the modeled collection")
    retain = Effect(False, current, catalog.exists)
    if index != len(stages) - 1:
        rules.add("output.terminal")
        return retain
    if "readConcern" in options:
        fields(options["readConcern"], ["level"])
        level = options["readConcern"]["level"]
        require(level in ("majority", "available", "local", "linearizable"), "one voting member")
        if level == "linearizable":
            rules.add("output.linearizable")
            return retain
        rules.add("output.read")
    result = aggregation.pipeline(list(documents.values()), stages[:-1], rules, options.get("let"))
    rows = result.members if type(result) is Bag else result
    if stage == "$merge":
        require("let" not in options, "no nested command scope")
        effect = Effect(*merge.apply(rows, arg, catalog, current, bypass, rules))
        if merge.settings(arg)[2:] == ("keepExisting", "discard"):
            require(effect.success and catalog.exists and effect.documents == current,
                    "only inert pairs on an existing destination are under review")
            return Effect(True, current, True, review="merge.inert_accept")
        return effect
    rules.add("stage.out")
    if db != destination[0]:
        rules.add("output.database")
    if catalog.exists:
        rules.add("output.replace")
    if len(catalog.indexes) > 1:
        rules.add("output.indexes")
    candidate = {}
    reject = catalog.constraint(candidate, set(), bypass)
    for doc in rows:
        writes.validate(doc)
        require(type(doc.get("_id")) is int, "materialized int32 identifiers")
        if doc["_id"] in candidate or reject(doc):
            rules.add("output.rollback")
            return retain
        candidate[doc["_id"]] = deepcopy(doc)
    return Effect(True, candidate, True, replaced=True)


def publish(catalog, effect):
    if effect.replaced:
        catalog.generation += 1
        catalog.identity = None
    catalog.exists = effect.exists
    return effect.documents


class Output:
    def __init__(self, name, *, cross_database=False):
        self.name = "output_" + name
        db = "catalog_" + self.name
        other = db + "_other" if cross_database else db
        self.source = Model(name, "source", db)
        self.destination = Model(name, "destination", other)
        self.steps = []

    def issue(self, model, request, **kwargs):
        require(model in (self.source, self.destination), "modeled namespace required")
        model.issue(request, **kwargs)
        self.steps.append(model.steps[-1])

    def insert(self, model, docs):
        self.issue(model, {"insert": model.collection, "documents": docs})

    def run(self, stages, **opts):
        src, dst = self.source, self.destination
        require(not src.state.live and not dst.state.live and src.state.catalog.exists, "quiescent input")
        rules = {"wire.frame", "wire.body"}
        effect = evaluate((src.database, src.collection), (dst.database, dst.collection), src.state.data,
                          dst.state.catalog, dst.state.data, stages, opts, rules)
        command = {"aggregate": src.collection, "pipeline": deepcopy(stages), "cursor": {},
                   **deepcopy(opts), "$db": src.database}
        if effect.success:
            rules.add("output.cursor")
            expected = ok(cursor=Contains({"id": Long(0), "ns": Kind.NONEMPTY, "firstBatch": []}))
        else:
            expected = fail()
        review = None
        if effect.review:
            review = SourceReview(effect.review, expected)
            expected = OneOf((expected, fail()))
            rules = {"wire.frame", "wire.body", "merge.inert"}
        self.steps.append(Step(tuple(sorted(rules)), command, expected, review=review))
        dst.state.data = publish(dst.state.catalog, effect)
        dst.state.durable = False

    def read(self, model, *, reopen=False):
        if reopen:
            self.issue(model, {"fsync": 1, "lock": False})
        self.issue(model, {"find": model.collection, "sort": {"_id": 1}}, reopen_before=reopen)

    def inspect(self):
        dst = self.destination
        self.issue(dst, {"listCollections": 1, "filter": {"name": dst.collection}, "nameOnly": True})
        if dst.state.catalog.exists:
            self.issue(dst, {"listIndexes": dst.collection})

    def finish(self, profile="standalone"):
        require(not self.source.state.live and not self.destination.state.live, "leaked cursor")
        return History(self.name, tuple(self.steps), profile)


def example(name, *, cross=False, duplicate=False):
    o = Output(name, cross_database=cross)
    o.insert(o.source, [{"_id": i, "x": 10 if duplicate and i == 3 else i * 10} for i in (3, 1, 2)])
    return o


def indexed(o):
    dst = o.destination
    o.insert(dst, [{"_id": 8, "x": 90}, {"_id": 9, "x": 10}])
    o.issue(dst, {"createIndexes": dst.collection, "indexes": [
        {"name": "unique_x", "key": {"x": 1}, "unique": True}]})


def replace(name, *, reopen):
    o = example(name)
    src, dst = o.source, o.destination
    indexed(o)
    o.run([{"$match": {"$expr": {"$gte": ["$_id", "$$threshold"]}}},
           {"$set": {"batch": "$$value"}}, {"$out": dst.collection}],
          let={"threshold": 2, "value": 42}, writeConcern={"w": 1})
    o.read(dst, reopen=reopen)
    o.inspect()
    o.insert(dst, [{"_id": 15, "x": 20}])
    o.read(dst)
    o.read(src)
    return o.finish()


def recovery():
    return replace("restart", reopen=True)


def histories():
    yield replace("replace", reopen=False)
    for cross in (False, True):
        o = example("cross" if cross else "create", cross=cross)
        dst = o.destination
        spec = {"db": dst.database, "coll": dst.collection} if cross else dst.collection
        o.run([{"$project": {"_id": 1}}, {"$out": spec}])
        o.inspect()
        o.read(dst)
        o.run([{"$match": {"_id": 99}}, {"$out": spec}])
        o.inspect()
        o.read(dst)
        o.read(o.source)
        yield o.finish()

    for existing in (False, True):
        o = example("conflict" if existing else "new_conflict", duplicate=True)
        dst = o.destination
        if existing:
            indexed(o)
        stages = [{"$sort": {"_id": 1}}]
        if not existing:
            stages.append({"$set": {"_id": "$x"}})
        o.run([*stages, {"$out": dst.collection}])
        o.inspect()
        o.read(dst)
        o.read(o.source)
        yield o.finish()

    o = example("validation")
    dst = o.destination
    o.issue(dst, {"create": dst.collection, "validator": {"x": {"$lt": 30}}})
    o.insert(dst, [{"_id": 9, "x": 2}])
    for bypass in (False, True):
        o.run([{"$sort": {"_id": 1}}, {"$out": dst.collection}], bypassDocumentValidation=bypass)
        o.read(dst)
    o.insert(dst, [{"_id": 6, "x": 33}])
    o.read(dst)
    o.read(o.source)
    yield o.finish()

    o = example("position")
    o.run([{"$out": o.destination.collection}, {"$match": {"_id": 1}}])
    o.inspect()
    o.read(o.source)
    yield o.finish()
