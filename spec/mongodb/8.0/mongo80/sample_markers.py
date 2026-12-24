"""Link an explicit release sampling UUID to its stored operation on the active analyzer."""

from dataclasses import replace

from . import bulk, observed_queries as observed, replica
from .cluster_catalog import identity
from .placement import cursor
from .query_analyzer import OFF, Sampling, full
from .routing import admin
from .terms import Binary, Bind, Contains, Kind, Number, Ref, Step, fail, ok, require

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


def internal_client():
    capabilities = {"minWireVersion": 0, "maxWireVersion": 25}
    return admin("sampler.member", {"hello": 1, "internalClient": capabilities},
                 ok(isWritablePrimary=True, maxWireVersion=Number(25, True)), member=True)


def begin(label, documents=DOCS):
    s = Sampling(label)
    m = s.m
    m.issue({"insert": m.collection, "documents": documents})
    identity(m)
    m.steps.append(internal_client())
    m.steps.extend(settings())
    s.configure(full(50.0))
    m.steps.append(ready(s))
    m.steps.append(ready(s, member=True))
    return s


def marked(op):
    s = begin("explicit_" + op)
    m = s.m
    coll = m.collection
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
    return finish(s, final)


def finish(s, final):
    m = s.m
    s.configure(OFF)
    m.steps.extend(settings(restore=True))
    read = {"find": m.collection, "sort": {"_id": 1}, "$db": m.database}
    m.steps.append(Step(("wire.frame", "wire.body", RULE), read, cursor(final, s.ns)))
    return replace(m.finish(), profile=replica.ROUTER)


QUERY = "$_originalQuery"
COLLATION = "$_originalCollation"
ALLOW = "$_allowShardKeyUpdatesWithoutFullShardKeyInQuery"
CLIENT_QUERY = {"x": 3}
CLIENT_COLLATION = {"locale": "en", "strength": 2}
TARGET = {"_id": 0}
SET = {"$set": {"y": 1}}


def dispatched(coll, op, uid):
    if op == "findAndModify":
        return {op: coll, "query": TARGET, "update": SET, ALLOW: False, "sampleId": uid}
    body = {"u": SET, ALLOW: False} if op == "update" else {"limit": 1}
    return {op: coll, op + "s": [{"q": TARGET, **body, "sampleId": uid}]}


def original_cmd(coll, op, uid):
    if op == "findAndModify":
        return {op: coll, "query": CLIENT_QUERY, "update": SET, "collation": CLIENT_COLLATION}
    body = {"u": SET} if op == "update" else {"limit": 1}
    item = {"q": CLIENT_QUERY, **body, "collation": CLIENT_COLLATION, "sampleId": uid}
    return {op: coll, op + "s": [Contains(item)]}


def forwarded(op):
    s = begin("forwarded_" + op)
    m = s.m
    uid = Binary(UUID_PREFIX + bytes((10 + WRITES.index(op), 0)), 4)
    request = {**dispatched(m.collection, op, uid), QUERY: CLIENT_QUERY, COLLATION: CLIENT_COLLATION,
               "writeConcern": {}, "$db": m.database}
    if op == "findAndModify":
        expected = ok(value=DOCS[0], lastErrorObject=Contains({"n": Number(1, True), "updatedExisting": True}))
    else:
        expected = ok(n=1, nModified=1) if op == "update" else ok(n=1)
    m.steps.append(Step(("wire.frame", "wire.body", "sampler.original"), request, expected, on_member=True))
    m.steps.append(witness(s, op, uid, original_cmd(m.collection, op, uid)))
    final = [DOCS[1]] if op == "delete" else [{**DOCS[0], "y": 1}, DOCS[1]]
    return finish(s, final)


def external(op, flag):
    s = Sampling("external_" + op.lower() + "_" + flag[2:].lower())
    m = s.m
    m.issue({"insert": m.collection, "documents": DOCS})
    uid = marker(op)
    request = dispatched(m.collection, op, uid)
    item = request if op == "findAndModify" else request[op + "s"][0]
    item.pop(ALLOW, None)
    # The release test sets a sampling ID and exactly one original field.
    m.steps.append(Step(("wire.frame", "wire.body", "sampler.external"),
                        {**request, flag: {}, "$db": m.database}, fail(72), on_member=True))
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    return replace(m.finish(), profile=replica.ROUTER)


def bulk_forward():
    s = Sampling("forwarded_bulk")
    m = s.m
    m.issue({"insert": m.collection, "documents": DOCS})
    m.steps.append(internal_client())
    b = bulk.Bulk(m.database, (m.collection,))
    b.states = {0: {i: d for i, d in enumerate(DOCS)}}
    b.issue([{"update": 0, "filter": TARGET, "updateMods": SET}], sequences=False)
    step, = b.steps
    item, = step.request["ops"]
    request = {**step.request, "ops": [{**item, ALLOW: False, "sampleId": marker("bulkWrite")}],
               QUERY: CLIENT_QUERY, COLLATION: CLIENT_COLLATION, "writeConcern": {}}
    m.steps.append(replace(step, request=request, rules=(*step.rules, "sampler.bulk_original"), on_member=True))
    b.read()
    m.steps.append(b.steps[-1])
    return replace(m.finish(), profile=replica.ROUTER)


def malformed(op, flag):
    # Include insert because the shared write declaration still parses these
    # paths there, even though insert has no query phase.
    s = Sampling("type_" + op + "_" + flag[2:].lower())
    m = s.m
    if op == "bulkWrite":
        cmd = {op: 1, "ops": [{"insert": 0, "document": DOCS[0]}], "nsInfo": [{"ns": s.ns}], "$db": "admin"}
    else:
        cmd = {op: m.collection, "documents": DOCS, "$db": m.database}
    m.steps.append(Step(("wire.frame", "wire.body", "sampler.original_type"), {**cmd, flag: 1}, fail(14)))
    m.issue({"find": m.collection})
    return m.finish()


def insert_forward():
    # Insert shares the base declaration but has no query phase.
    from .option_pairs import malformed
    m = Sampling("forwarded_insert").m
    m.steps.append(internal_client())
    m.issue({"insert": m.collection, "documents": DOCS})
    step = m.steps.pop()
    request = {**step.request, QUERY: {"x": 99}, COLLATION: CLIENT_COLLATION, "writeConcern": {}}
    for field in (QUERY, COLLATION):
        m.steps.append(Step(("wire.frame", "wire.body", "sampler.original_type"),
                            malformed(request, field, 1), fail(14), on_member=True))
    m.steps.append(Step(("wire.frame", "wire.body", "find.read"),
                        {"find": m.collection, "$db": m.database}, cursor([], m.database + "." + m.collection)))
    m.steps.append(replace(step, rules=(*step.rules, "sampler.insert_original"), request=request, on_member=True))
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    return replace(m.finish(), profile=replica.ROUTER)


def contrasts(plan):
    """Only direct member commands with exactly one sample identifier."""
    from . import declared_booleans, declared_catalog
    steps = []
    for step in plan.steps:
        if (step.on_member and ((step.command in READS and RULE in step.rules)
                                or {"sampler.original", "sampler.bulk_original"}.intersection(step.rules))):
            prefix = {"update": "updates[].", "delete": "deletes[].", "bulkWrite": "ops[]."}.get(step.command, "")
            bad = declared_catalog.rejected(step, prefix + "sampleId", "declaration.sample_uuid")
            steps.append(replace(bad, on_member=True))
            if QUERY in step.request:
                for field in (QUERY, COLLATION):
                    bad = declared_catalog.rejected(step, field, "declaration.original_object")
                    steps.append(replace(bad, on_member=True))
                if step.command != "delete":
                    for bad in declared_booleans.errors(step, prefix + ALLOW, rule="declaration.sample_option"):
                        steps.append(replace(bad, on_member=True))
        steps.append(step)
    return replace(plan, steps=tuple(steps))


def original_cases():
    return (contrasts(bulk_forward()), insert_forward(),
            *(external(op, flag) for op in WRITES for flag in (QUERY, COLLATION)))


def cases():
    return (*(contrasts(marked(op)) for op in READS), *(marked(op) for op in WRITES),
            *(contrasts(forwarded(op)) for op in WRITES))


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
