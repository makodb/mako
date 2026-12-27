"""Collection helper cases and the shared population for separate raw command programs."""

from dataclasses import dataclass

from .model import Model
from .terms import Contains, FrequentValues, IfPresent, Kind, Number, OneOf, Step, require


@dataclass(frozen=True)
class Analyze(Step):
    """An invocation of db.collection.analyzeShardKey by the configured shell."""


def population():
    keys = [k for k in range(10) for _ in range(10 - k)]
    return [{"_id": i, "code": k} for i, k in enumerate(keys)]


def metrics(rows, field):
    require(field in ("_id", "code"), "indexed candidate")
    counts = {}
    for row in rows:
        k = row[field]
        counts[k] = counts.get(k, 0) + 1
    total = Number(len(rows), True)
    nature = OneOf(tuple(Contains({"type": label}) for label in ("monotonic", "not monotonic", "unknown")))
    return Contains({"numDocsTotal": total, "numDocsSampled": total,
                     "numOrphanDocs": IfPresent(Number(0, True)), "avgDocSizeBytes": Kind.POSITIVE,
                     "numDistinctValues": Number(len(counts), True), "isUnique": field == "_id",
                     "mostCommonValues": FrequentValues(field, counts, 5), "monotonicity": nature})


def invoke(model, field, **sample):
    options = {"keyCharacteristics": True, "readWriteDistribution": False, **sample}
    req = {"analyzeShardKey": {field: 1}, "opts": options,
           "database": model.database, "collection": model.collection}
    invalid = (set(sample) == {"sampleSize", "sampleRate"} or
               "sampleRate" in sample and not 0 < sample["sampleRate"] <= 1)
    supported = field == "_id" or any(
        spec["key"] == {field: 1} and not {"sparse", "partialFilterExpression", "collation"}.intersection(spec)
        for spec in model.state.catalog.indexes.values())
    if model.profile == "standalone" or invalid or not supported:
        rules = ("analysis.standalone" if model.profile == "standalone" else
                 "analysis.sample" if invalid else "analysis.index",)
        result = Contains({"success": False, "serverError": Kind.INTEGER}, ("metrics",))
    else:
        rows = list(model.state.data.values())
        require(sample == {"sampleRate": 1.0} or sample == {"sampleSize": len(rows)}, "full population")
        rules = ("analysis.count", "analysis.frequency")
        result = Contains({"success": True, "metrics": metrics(rows, field)}, ("serverError",))
    return Analyze(rules, req, result)


def cases():
    yield "unsupported", "standalone", "_id", {"sampleRate": 1.0}
    yield "unique", "replica", "_id", {"sampleSize": len(population())}
    yield "repeated", "replica", "code", {"sampleRate": 1.0}
    for label in ("few", "missing", "sparse", "partial"):
        yield label, "replica", "code", {"sampleRate": 1.0}
    yield "both", "replica", "_id", {"sampleSize": len(population()), "sampleRate": 1.0}
    yield "zero", "replica", "_id", {"sampleRate": 0.0}
    yield "large", "replica", "_id", {"sampleRate": 1.5}


def fixture(label, profile, *, prefix=""):
    db = "catalog_analysis_" + prefix + label
    m = Model("analyze_" + prefix + label, "items", db, profile=profile)
    rows = population()
    if label == "few":
        for row in rows:
            row["code"] %= 3
    definition = {"key": {"other" if label == "missing" else "code": 1}, "name": "candidate"}
    if label == "sparse":
        definition["sparse"] = True
    if label == "partial":
        definition["partialFilterExpression"] = {"code": {"$gte": 0}}
    m.issue({"insert": m.collection, "documents": rows})
    m.issue({"createIndexes": m.collection, "indexes": [definition]})
    return m


def histories():
    for label, profile, field, sample in cases():
        m = fixture(label, profile)
        m.steps.append(invoke(m, field, **sample))
        m.issue({"find": m.collection, "filter": {}, "sort": {"_id": 1}})
        yield m.finish()
