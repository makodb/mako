"""MongoDB 8.0.38 command grammar and result types, independent of shell translation."""

from dataclasses import replace

from . import replica, shard_analysis, stable_client
from .client import Client
from .model import Model
from .terms import Contains, IfPresent, Kind, Long, LongFrequencies, Number, OneOf, Step, fail, ok, require

SUITE = "shard-analysis-command"
WIRE = ("wire.frame", "wire.body", "analysis.command")
OUTPUT = ("keyCharacteristics", "readDistribution", "writeDistribution")


def characteristics(rows, field):
    metrics = shard_analysis.metrics(rows, field).fields
    top = metrics["mostCommonValues"]
    key = "recordIdCorrelationCoefficient"
    known = tuple(Contains({"type": label, key: Kind.CORRELATION}) for label in ("monotonic", "not monotonic"))
    order = OneOf((*known, Contains({"type": "unknown"}, (key,))))
    return Contains({**metrics, "monotonicity": order,
                     "numDocsTotal": Long(len(rows)), "numDocsSampled": Long(len(rows)),
                     "numOrphanDocs": IfPresent(Long(0)), "avgDocSizeBytes": Kind.POSITIVE_INT64,
                     "numDistinctValues": Long(len(top.counts)),
                     "mostCommonValues": LongFrequencies(field, top.counts, top.limit)})


def empty_distribution(*verbs):
    return {"sampleSize": {key: Long(0) for key in ("total", *verbs)}}


def command(namespace, field, rows, *, error=None, rejection=None, **options):
    request = {"analyzeShardKey": namespace, "key": {field: 1}, **options, "$db": "admin"}
    if rejection:
        result = fail(error) if error else Contains({"ok": Number(0), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY})
        return Step((*WIRE, rejection), request, replace(result, absent=OUTPUT))
    require(error is None and rows, "populated namespace and no pending rejection")
    fields = {}
    rules = list(WIRE)
    if options.get("keyCharacteristics", True):
        require(options.get("sampleSize", len(rows)) >= len(rows) and options.get("sampleRate", 1.0) == 1.0,
                "measure the complete data set")
        fields["keyCharacteristics"] = characteristics(rows, field)
        rules.extend(("analysis.count", "analysis.frequency", "analysis.widths"))
    if options.get("readWriteDistribution", True):
        require(len({row[field] for row in rows}) >= 1000, "enough distinct values for 100 ranges")
        fields["readDistribution"] = empty_distribution("find", "aggregate", "count", "distinct")
        fields["writeDistribution"] = empty_distribution("update", "delete", "findAndModify")
        rules.append("analysis.unsampled")
    require(fields, "at least one family of results")
    result = ok(**fields)
    return Step(tuple(rules), request, replace(result, absent=result.absent + tuple(k for k in OUTPUT if k not in fields)))


def cases():
    for label, profile, field, sample in shard_analysis.cases():
        rejection, code = None, None
        if profile == "standalone":
            rejection, code = "analysis.deployment", 20
        elif label in ("sparse", "partial", "missing"):
            rejection, code = "analysis.index", 20
        elif label in ("both", "zero", "large"):
            rejection, code = "analysis.sample", 72 if label == "both" else None
        yield label, profile, field, rejection, code, {"keyCharacteristics": True, "readWriteDistribution": False, **sample}
    for label, options, code in (
            ("no_metrics", {"keyCharacteristics": False}, 72),
            ("zero_size", {"sampleSize": 0}, None),
            ("negative", {"sampleRate": -0.1}, None),
            ("negative_size", {"sampleSize": Long(-1)}, None),
            ("bad_bool", {"keyCharacteristics": "true"}, None),
            ("bad_rate", {"sampleRate": "1"}, None)):
        yield label, "replica", "_id", "analysis.options", code, {"readWriteDistribution": False, **options}
    yield "primary", "replica", "_id", None, None, {
        "readWriteDistribution": False, "sampleSize": Long(55), "$readPreference": {"mode": "primary"}}


def readback(m):
    m.issue({"find": m.collection, "filter": {}, "sort": {"_id": 1},
             "batchSize": len(m.state.data) + 1})


def histories():
    for label, profile, field, rejection, code, options in cases():
        m = shard_analysis.fixture(label, profile, prefix="wire_")
        rows = list(m.state.data.values())
        step = command(m.database + "." + m.collection, field, rows, rejection=rejection, error=code, **options)
        m.steps.append(step)
        readback(m)
        corrections = {"bad_bool": {"keyCharacteristics": True}, "bad_rate": {"sampleRate": 1.0},
                       "zero_size": {"sampleSize": Long(len(rows))}}
        if label in corrections:
            fixed = {**options, **corrections[label]}
            m.steps.append(command(m.database + "." + m.collection, field, rows, **fixed))
            readback(m)
        yield m.finish()

    m = Model("analyze_wire_namespace", "items", "catalog_analysis_wire_namespace", profile="replica")
    ns = m.database + "." + m.collection
    for code in (26, 20):
        m.steps.append(command(ns, "_id", [], rejection="analysis.namespace", error=code))
        if code == 26:
            m.issue({"create": m.collection})
        readback(m)
    yield m.finish()

    m = Model("analyze_wire_distribution", "items", "catalog_analysis_wire_distribution", profile="replica")
    rows = [{"_id": i} for i in range(1024)]
    m.issue({"insert": m.collection, "documents": rows})
    for opts in ({}, {"keyCharacteristics": False}, {"keyCharacteristics": True, "readWriteDistribution": True}):
        m.steps.append(command(m.database + "." + m.collection, "_id", rows, **opts))
        readback(m)
    yield m.finish()


def clients():
    c = Client("analysis_command")
    rows = shard_analysis.population()
    c.insert(rows, many=True)
    measure = command("contract." + c.collection, "_id", rows, sampleRate=1.0, readWriteDistribution=False)
    c.calls.extend(replica.simple_admin(c.name, "client.analysis", (measure,)).steps)
    c.find({}, sort={"_id": 1})
    yield from stable_client.ordinary([replace(c.finish(), profile="replica")])
