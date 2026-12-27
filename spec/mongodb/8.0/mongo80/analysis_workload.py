"""Predict analysis metrics from a finite set of independently witnessed samples."""

from dataclasses import replace

from . import analysis_command as analysis, replica, sample_markers as marks
from .model import Model
from .placement import cursor
from .query_analyzer import OFF
from .routing import WIRE, admin
from .terms import Binary, Contains, IfPresent, Long, Number, Step, ok

SUITE = "analysis-workload"
ROWS = 1024
RANGES = 100
FIRST = {"_id": -1}
LAST = {"_id": ROWS}
# All sampled split points lie inside [0, ROWS), so this range intersects
# every interval but remains a range predicate on the candidate key.
RANGE = {"_id": {"$gte": -1}}
OTHER = {"x": -1}
CHANGE = {"$set": {"x": -2}}


def distribution(read):
    suffix = "Reads" if read else "Writes"
    sizes = {"find": 1, "aggregate": 1, "count": 1, "distinct": 1} if read else {
        "update": 2, "delete": 1, "findAndModify": 1}
    counts = {"SingleShard" + suffix: 2, "MultiShard" + suffix: 1,
              "ScatterGather" + suffix: 1}
    if not read:
        counts.update(ShardKeyUpdates=0, SingleWritesWithoutShardKey=1, MultiWritesWithoutShardKey=1)
    sizes["total"] = sum(sizes.values())
    fields = {"sampleSize": {k: Long(n) for k, n in sizes.items()}}
    for name, count in counts.items():
        fields["num" + name] = IfPresent(Long(count))
        fields["percentageOf" + name] = 100.0 * count / sizes["total"]
    fields["num" + suffix + "ByRange"] = [Long(3), *([Long(2)] * (RANGES - 2)), Long(3)]
    return Contains(fields)


def submit(s, ordinal, command, expected):
    op = next(iter(command))
    uid = Binary(marks.UUID_PREFIX + bytes((40, ordinal)), 4)
    if op in marks.READS:
        request = {**command, "sampleId": uid}
        query = command.get("filter", command.get("query"))
        if op == "aggregate":
            query = command["pipeline"][0]["$match"]
        detail = {"filter": query, "collation": {"locale": "simple"} if op == "aggregate" else {}}
        concerns = {"readConcern": {}}
        if op == "aggregate":
            concerns["writeConcern"] = {}
    else:
        concerns = {"writeConcern": {}}
        if op == "findAndModify":
            request = detail = {**command, "sampleId": uid}
        else:
            key = op + "s"
            item, = command[key]
            marked = {**item, "sampleId": uid}
            request = {op: s.m.collection, key: [marked]}
            detail = {op: s.m.collection, key: [Contains(marked)]}
    cmd = {**request, **concerns, "$db": s.m.database}
    s.m.steps.append(Step((*WIRE, "analysis.workload"), cmd, expected, on_member=True))
    return marks.witness(s, op, uid, detail)


def operations(s):
    coll = s.m.collection
    yield {"find": coll, "filter": FIRST}, cursor([], s.ns)
    yield {"aggregate": coll, "pipeline": [{"$match": LAST}], "cursor": {}}, cursor([], s.ns)
    yield {"count": coll, "query": RANGE}, ok(n=Number(ROWS, True))
    yield {"distinct": coll, "key": "x", "query": OTHER}, ok(values=[])
    yield {"update": coll, "updates": [{"q": FIRST, "u": CHANGE}]}, ok(n=0, nModified=0)
    yield {"delete": coll, "deletes": [{"q": LAST, "limit": 1}]}, ok(n=0)
    bounded = {"q": {**RANGE, **OTHER}, "u": CHANGE, "multi": True}
    yield {"update": coll, "updates": [bounded]}, ok(n=0, nModified=0)
    yield {"findAndModify": coll, "query": OTHER, "update": CHANGE}, ok(
        value=None, lastErrorObject=Contains({"n": Number(0, True), "updatedExisting": False}))


def measured():
    rows = [{"_id": i, "x": i} for i in range(ROWS)]
    s = marks.begin("distribution", rows)
    steps = s.m.steps
    key = "analyzeShardKeyNumRanges"
    steps.append(admin("analysis.ranges", {"getParameter": 1, key: 1}, ok(**{key: RANGES}), member=True))
    saved = [submit(s, i, cmd, reply) for i, (cmd, reply) in enumerate(operations(s))]
    steps.extend(saved)
    s.configure(OFF)
    steps.extend(marks.settings(restore=True))
    request = {"analyzeShardKey": s.ns, "key": {"_id": 1}, "keyCharacteristics": False,
               "readWriteDistribution": True}
    fields = ok(readDistribution=distribution(True), writeDistribution=distribution(False))
    answer = replace(fields, absent=(*fields.absent, "keyCharacteristics"))
    steps.append(admin("analysis.populated", request, answer))
    analysis.readback(s.m)
    return replace(s.m.finish(), profile=replica.ROUTER)


def ordered(reverse):
    name = "analysis_order_" + ("descending" if reverse else "ascending")
    m = Model(name, "items", "catalog_" + name, profile="replica")
    rows = [{"_id": i} for i in range(100)]
    if reverse:
        rows.reverse()
    m.issue({"insert": m.collection, "documents": rows})
    request = analysis.command(m.database + "." + m.collection, "_id", rows, sampleRate=1.,
                               readWriteDistribution=False)
    metrics = request.expect.fields["keyCharacteristics"]
    order = {"type": "monotonic", "recordIdCorrelationCoefficient": -1. if reverse else 1.}
    details = Contains({**metrics.fields, "monotonicity": Contains(order)}, ("note",))
    m.steps.append(replace(request, rules=(*request.rules, "analysis.direction"),
                           expect=replace(request.expect, fields={**request.expect.fields,
                                                                  "keyCharacteristics": details})))
    analysis.readback(m)
    return m.finish()


def histories():
    yield ordered(False)
    yield ordered(True)
    yield measured()
