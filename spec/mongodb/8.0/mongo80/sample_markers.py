"""Link an explicit release sampling UUID to its stored operation on the active analyzer."""

from dataclasses import replace

from . import bulk, observed_queries as observed, replica
from .cluster_catalog import identity
from .placement import cursor
from .query_analyzer import OFF, Sampling, full
from .routing import admin
from .terms import Binary, Bind, Contains, Kind, Number, Ref, Step, ok, require

SUITE = "sample-markers"
READS = ("find", "aggregate", "count", "distinct")
WRITES = ("update", "delete", "findAndModify")
DOCS = [{"_id": i, "x": i + 3} for i in range(2)]
RULE = "sampler.explicit"
WAIT = "sampler.marker"
READY = "sampler.routed_ready"
MEMBER = "sampler.shard_ready"
UUID_PREFIX = bytes.fromhex("0b6dc31843e2485f855d1fd4d302")


def marker(op, index=0):
    ordinal = (*READS, *WRITES, "insert", "bulkWrite").index(op)
    require(type(index) is int and 0 <= index < 2, "marker item index")
    return Binary(UUID_PREFIX + bytes((ordinal, index)), 4)


def witness(s, name, uid, cmd):
    expected = Contains({"_id": uid, "collectionUuid": s.m.state.catalog.identity, "ns": s.ns,
                         "cmdName": name, "cmd": Contains(cmd), "expireAt": Kind.WALL_TIME})
    listing = observed.listing({"namespace": s.ns}, {"_id": uid})
    step = admin(WAIT, listing, cursor([expected], observed.ADMIN))
    return replace(step, pending=observed.EMPTY)


def interval(key, *, member, restore=False):
    handle = Ref(key, Kind.POSITIVE)
    if not restore:
        yield admin("sampler.intervals", {"getParameter": 1, key: 1}, ok(**{key: Bind(key, Kind.POSITIVE)}),
                    member=member)
    value = handle if restore else 1
    yield admin("sampler.intervals", {"setParameter": 1, key: value}, ok(was=Number(1) if restore else handle),
                member=member)


def settings(*, restore=False):
    yield from interval("queryAnalysisWriterIntervalSecs", member=True, restore=restore)
    yield from interval("queryAnalysisSamplerConfigurationRefreshSecs", member=False, restore=restore)


def ready(s, *, member=False):
    match = {"desc": "query analyzer", "ns": s.ns}
    stages = [{"$currentOp": {"allUsers": True, "localOps": True}}, {"$match": match}]
    fields = {**match, "collUuid": s.m.state.catalog.identity, "startTime": Kind.WALL_TIME,
              "sampledReadsCount": Kind.COUNTER, "sampledWritesCount": Kind.COUNTER,
              "samplesPerSecond": Number(50)}
    row = Contains(fields, ("sampledReadsBytes", "sampledWritesBytes"))
    cmd = {"aggregate": 1, "pipeline": stages, "cursor": {}}
    if member:
        del fields["samplesPerSecond"]
        fields.update(sampledReadsBytes=Kind.COUNTER, sampledWritesBytes=Kind.COUNTER)
        row = Contains(fields, ("samplesPerSecond",))
        cmd.update(readConcern={}, writeConcern={})
        return replace(admin(MEMBER, cmd, cursor([row], observed.ADMIN), member=True), pending=observed.EMPTY)
    return replace(admin(READY, cmd, cursor([row], observed.ADMIN)), pending=observed.EMPTY)


def marked(op):
    s = Sampling("explicit_" + op)
    m = s.m
    coll = m.collection
    m.issue({"insert": coll, "documents": DOCS})
    identity(m)
    capabilities = {"minWireVersion": 0, "maxWireVersion": 25}
    m.steps.append(admin("sampler.member", {"hello": 1, "internalClient": capabilities},
                         ok(isWritablePrimary=True, maxWireVersion=Number(25, True)), member=True))
    m.steps.extend(settings())
    s.configure(full(50.0))
    m.steps.append(ready(s))
    m.steps.append(ready(s, member=True))
    selector = {"x": 3}
    uid = marker(op)
    base = {op: coll}
    observations = []
    final = DOCS
    if op in READS:
        options = {"find": {"filter": selector}, "aggregate": {"pipeline": [{"$match": selector}], "cursor": {}},
                   "count": {"query": selector}, "distinct": {"key": "_id", "query": selector}}
        request = {**base, **options[op], "sampleId": uid}
        expected = {"count": ok(n=Number(1, True)), "distinct": ok(values=[0])}.get(op, cursor([DOCS[0]], s.ns))
        collation = {"locale": "simple"} if op == "aggregate" else {}
        observations.append(witness(s, op, uid, {"filter": selector, "collation": collation}))
    elif op == "findAndModify":
        request = {**base, "query": selector, "update": {"$set": {"y": 1}}, "sampleId": uid}
        expected = ok(value=DOCS[0], lastErrorObject=Contains({"n": Number(1, True), "updatedExisting": True}))
        final = [{**DOCS[0], "y": 1}, DOCS[1]]
        observations.append(witness(s, op, uid, request))
    else:
        require(op in ("update", "delete"), "two-item sampled write")
        array = op + "s"
        items = []
        for i, doc in enumerate(DOCS):
            value = {"u": {"$set": {"y": i}}} if op == "update" else {"limit": 1}
            entry = {"q": {"_id": doc["_id"]}, **value, "sampleId": marker(op, i)}
            items.append(entry)
            observations.append(witness(s, op, entry["sampleId"], {**base, array: [Contains(entry)]}))
        request = {**base, array: items}
        expected = ok(n=2, nModified=2) if op == "update" else ok(n=2)
        final = [{**doc, "y": i} for i, doc in enumerate(DOCS)] if op == "update" else []
    concern = {"readConcern": {}} if op in READS else {"writeConcern": {}}
    if op == "aggregate":
        concern["writeConcern"] = {}
    m.steps.append(Step(("wire.frame", "wire.body", RULE), {**request, **concern, "$db": m.database}, expected,
                        on_member=True))
    m.steps.extend(observations)
    s.configure(OFF)
    m.steps.extend(settings(restore=True))
    read = {"find": coll, "sort": {"_id": 1}, "$db": m.database}
    m.steps.append(Step(("wire.frame", "wire.body", RULE), read, cursor(final, s.ns)))
    return replace(m.finish(), profile=replica.ROUTER)


def cases():
    return tuple(marked(op) for op in (*READS, *WRITES))


def unsupported():
    s = Sampling("insert_marker")
    m = s.m
    request = {"insert": m.collection, "documents": DOCS, "sampleId": marker("insert"), "$db": m.database}
    failure = Contains({"ok": Number(0), "codeName": "IDLUnknownField", "code": Kind.INTEGER,
                        "errmsg": Kind.NONEMPTY})
    m.steps.append(Step(("wire.frame", "wire.body", "sampler.unsupported"), request, failure))
    m.issue({"find": m.collection})
    return m.finish()


def bulk_write():
    model = bulk.Bulk("bulk_sample_marker", ("docs",))
    model.issue([{"insert": 0, "document": doc} for doc in DOCS])
    model.issue([{"update": 0, "filter": {"_id": 0}, "updateMods": {"$set": {"x": 2}}},
                 {"delete": 0, "filter": {"_id": 1}}])
    step = model.steps[-1]
    ops = [{**entry, "sampleId": marker("bulkWrite", i)} for i, entry in enumerate(step.request["ops"])]
    model.steps[-1] = replace(step, rules=(*step.rules, "sampler.bulk"), request={**step.request, "ops": ops})
    return model.finish()
