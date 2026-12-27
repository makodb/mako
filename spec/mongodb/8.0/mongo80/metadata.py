"""Stable API catalog checks over a fresh set of private namespaces."""

from copy import deepcopy
from dataclasses import replace

from . import replica, routing
from .atomic_client import AtomicClient
from .client import Call
from .model import Model
from .stable import STRICT, error
from .terms import IndexFindings, RepeatedText
from .terms import Bag, Contains, History, IfPresent, Kind, Number, OneOf, SourceReview, Step, fail, ok, require

WIRE = ("wire.frame", "wire.body")
TEXT = {"name": "item_text", "key": {"item": "text"}}
SPARSE = {"name": "by_price", "key": {"price": 1}, "sparse": True}


def check_metadata(catalogs, database=None, collection=None, *, strict=True, deprecation=True):
    require(type(strict) is bool and type(deprecation) is bool, "version flags")
    api = {"version": "1", "strict": strict, "deprecationErrors": deprecation}
    body = {"validateDBMetadata": 1, "apiParameters": api}
    for key, value in (("db", database), ("collection", collection)):
        if value is not None:
            require(type(value) is str and value and "." not in value, "simple namespace component")
            body[key] = value
    errors = []
    for (db, coll), catalog in catalogs.items():
        if not catalog.exists or database not in (None, db) or collection not in (None, coll):
            continue
        require(catalog.validator is None, "no expression validation")
        for spec in catalog.indexes.values():
            require(set(spec) == {"name", "key"} or spec == SPARSE, "ordinary, sparse or default text index")
            if strict and ("text" in spec["key"].values() or spec == SPARSE):
                errors.append(Contains({"ns": db + "." + coll, "code": Number(323, True),
                                        "codeName": "APIStrictError", "errmsg": Kind.NONEMPTY}))
    # A successful command can report incompatible metadata. See the example
    # at validateDBMetadata lines 264-280 and the C reply parser.
    expected = ok(apiVersionErrors=Bag(errors), hasMoreErrors=IfPresent(False))
    return Step((*WIRE, "metadata.scope", "metadata.result"), {**body, "$db": "admin"}, expected)


def oversized():
    """Each half fits. A global reply cannot include all hundred index names."""
    name = RepeatedText("a", 200000)
    scopes = ("catalog_meta_large_a", "catalog_meta_large_b")
    tracked = {db: [] for db in scopes}
    steps = [check_metadata({})]
    for i in range(100):
        db, coll = scopes[i // 50], "items" + str(i)
        tracked[db].append(db + "." + coll)
        spec = {"key": {"p": 1}, "name": name, "sparse": True}
        body = {"createIndexes": coll, "indexes": [spec], "$db": db}
        reply = ok(numIndexesBefore=Number(1, True), numIndexesAfter=Number(2, True))
        steps.append(Step((*WIRE, "metadata.large_index"), body, replace(reply, absent=(*reply.absent, "note"))))

    error = Contains({"ns": Kind.NONEMPTY, "code": Number(323, True),
                      "codeName": "APIStrictError", "errmsg": Kind.NONEMPTY})
    for db in (None, *scopes):
        body = {"validateDBMetadata": 1, "apiParameters": {"version": "1", "strict": True}}
        if db:
            body["db"] = db
        entries = tuple(ns for key in scopes if db in (None, key) for ns in tracked[key])
        findings = IndexFindings(entries, error, name, db is None)
        reply = ok(apiVersionErrors=findings, hasMoreErrors=True if db is None else IfPresent(False))
        steps.append(Step((*WIRE, "metadata.large_reply"), {**body, "$db": "admin"}, reply))
    steps.append(check_metadata({}, strict=False))
    return History("metadata_oversized", tuple(steps))


def routed():
    m = Model("metadata_router", "items", "catalog_meta_router")

    def validate(strict=True):
        catalogs = {(m.database, m.collection): m.state.catalog}
        check = check_metadata(catalogs, m.database, m.collection, strict=strict)
        fields = check.expect.fields
        errors = Bag([Contains({**entry.fields, "shard": routing.SHARD})
                      for entry in fields["apiVersionErrors"].members])
        reply = replace(check.expect, fields={**fields, "apiVersionErrors": errors})
        m.steps.append(replace(check, rules=(*check.rules, "metadata.shard"), expect=reply))

    m.issue({"create": m.collection})
    validate()
    m.issue({"createIndexes": m.collection, "indexes": [TEXT]})
    validate()
    validate(False)
    m.issue({"dropIndexes": m.collection, "index": TEXT["name"]})
    validate()
    return replace(m.finish(), profile=replica.ROUTER)


def inventory():
    models = {}
    steps = []

    def issue(db, coll, cmd):
        m = models.setdefault((db, coll), Model("metadata", coll, db))
        m.issue(cmd)
        steps.append(m.steps.pop())

    def validate(*args, **kwargs):
        catalogs = {key: model.state.catalog for key, model in models.items()}
        steps.append(check_metadata(catalogs, *args, **kwargs))

    a, b = "catalog_meta_a", "catalog_meta_b"
    for db, coll in ((a, "sales"), (a, "stock"), (b, "sales"), (b, "stock")):
        issue(db, coll, {"create": coll})
        issue(db, coll, {"insert": coll, "documents": [{"_id": 1, "item": "hat", "price": 3}]})
    validate()
    for db, coll in ((a, "sales"), (a, "stock"), (b, "sales")):
        issue(db, coll, {"createIndexes": coll, "indexes": [TEXT]})
    issue(b, "stock", {"createIndexes": "stock", "indexes": [{"name": "price", "key": {"price": 1}}]})
    for db, coll in ((a, "sales"), (b, "stock"), (None, "sales"), (a, None), (None, None)):
        validate(db, coll)
    validate(a, "sales", strict=False)
    validate(a, "sales", deprecation=False)
    validate(a, "sales")
    for db, coll in models:
        issue(db, coll, {"listIndexes": coll})
        issue(db, coll, {"find": coll, "sort": {"_id": 1}})
    issue(a, "sales", {"dropIndexes": "sales", "index": TEXT["name"]})
    validate(a, "sales")
    validate()
    return History("metadata_scopes", tuple(steps))


def restrictions():
    def seeded(name):
        m = Model("metadata_" + name, "items", "catalog_meta_" + name)
        m.issue({"insert": m.collection, "documents": [{"_id": 1, "price": 3, "item": "hat"}]})
        return m

    m = seeded("sparse")
    # Infer both complete transitions from the catalog algebra before I/O.
    # Both outcomes must respect the postcondition. Check strict exclusion
    # independently on the command and the resulting catalog.
    built = deepcopy(m)
    create = {"createIndexes": m.collection, "indexes": [SPARSE]}
    listing = {"listIndexes": m.collection}
    built.issue(create)
    built.issue(listing)
    m.issue(listing)
    unchanged = m.steps.pop()
    for request, rejected, accepted in (
            ({**create, **STRICT, "$db": m.database}, error("api.strict"), built.steps[-2].expect),
            (unchanged.request, unchanged.expect, built.steps[-1].expect)):
        pair = OneOf((rejected, accepted), agreement="strict_sparse")
        m.steps.append(Step((*WIRE, "metadata.index_effect"), request, pair,
                            review=SourceReview("metadata.sparse", rejected)))
    yield m.finish()

    m = seeded("text")
    body = {"createIndexes": m.collection, "indexes": [TEXT], **STRICT, "$db": m.database}
    m.steps.append(Step((*WIRE, "metadata.restrict"), body, error("api.strict")))
    m.issue({"listIndexes": m.collection})
    yield m.finish()
    m = seeded("hint")
    c = m.collection
    m.issue({"createIndexes": c, "indexes": [SPARSE]})
    for strict in (True, False):
        probe = check_metadata({(m.database, c): m.state.catalog}, m.database, c, strict=strict)
        m.steps.append(replace(probe, rules=(*probe.rules, "metadata.sparse_report")))
    for strict in (False, True, False):
        m.issue({"find": c, "filter": {"price": 3}})
        step = m.steps.pop()
        command = {**step.request, "hint": SPARSE["name"]}
        if strict:
            expected = Contains({**fail(2).fields, "codeName": "BadValue"})
            m.steps.append(Step((*WIRE, "metadata.ignore"), {**command, **STRICT}, expected))
        else:
            m.steps.append(replace(step, rules=(*step.rules, "metadata.hint"), request=command))
    m.issue({"dropIndexes": c, "index": SPARSE["name"]})
    probe = check_metadata({(m.database, c): m.state.catalog}, m.database, c)
    m.steps.append(replace(probe, rules=(*probe.rules, "metadata.sparse_report")))
    yield m.finish()


def clients():
    c = AtomicClient("metadata")
    c.insert([{"_id": 1, "item": "scarf"}])
    c.setup({"createIndexes": c.collection, "indexes": [TEXT]})
    for strict in (True, False):
        step = check_metadata({("contract", c.collection): c.catalog}, "contract", c.collection, strict=strict)
        cmd = dict(step.request)
        db = cmd.pop("$db")
        request = {"api": "mongoc_client_command_simple", "database": db, "command": cmd}
        event = {"name": step.command, "database": db,
                 "command": Contains(cmd, ("readConcern", "writeConcern", "$readPreference"))}
        result = Contains({"events": [event], "success": True, "reply": step.expect}, ("error",))
        c.calls.append(Call(("client.monitor", "client.metadata"), step.command, request, result))
    c.find({}, sort={"_id": 1})
    yield c.finish()
