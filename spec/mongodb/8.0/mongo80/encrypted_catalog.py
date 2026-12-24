"""Versioned encrypted-field shapes, raw declarations and metadata-only compaction."""

from dataclasses import dataclass, field

from .client import Call, ClientHistory
from .encrypted_metadata import COMPACT, FIELD, FRAME, missing
from .placement import cursor
from .terms import Bag, Binary, Bind, Contains, History, Kind, Long, Number, OneOf, Ref, Step, fail, ok


SUITE = "encrypted-catalog"
RECORDS = "records"
ESC = "enxcol_.records.esc"
ECOC = "enxcol_.records.ecoc"
TEMP = ECOC + ".compact"
OLD_CACHE = "enxcol_.records.ecc"
STATES = {"escCollection": ESC, "ecocCollection": ECOC}
CLUSTER = {"key": {"_id": 1}, "unique": True}
QUERY = {"queryType": "equality", "contention": Long(2)}
RANGE = {"queryType": "range", "min": 1.0, "max": 100.0, "sparsity": Long(2), "precision": 2,
         "trimFactor": 1, "contention": Long(0)}
# No records are encrypted or decrypted in this family. This value
# occupies the required binary slot in the empty metadata fixture.
INERT = Binary(bytes(range(32)))
REJECT = Contains({"ok": Number(0), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY}, ("stats",))


def encrypted(query=QUERY, *, array=False, **extra):
    query = dict(query)
    field = {**FIELD, "queries": [query] if array else query}
    if query.get("queryType") == "range":
        field["bsonType"] = "double"
    return {"fields": [field], **extra}


def schema(options):
    # Both forms are declared. Insist on exactly one query and its
    # complete explicit content, including numeric bounds and widths.
    item, = options["fields"]
    query = item["queries"]
    if type(query) is list:
        query, = query
    one = Contains(query)
    variant = OneOf((Contains({**item, "queries": one}), Contains({**item, "queries": [one]})))
    return Contains({**STATES, "fields": [variant]})


def statistics():
    return {"ecoc": {"read": Long(0), "deleted": Long(0)},
            "esc": {k: Long(0) for k in ("read", "inserted", "updated", "deleted")}}


@dataclass
class Catalog:
    label: str
    steps: list = field(default_factory=list)

    @property
    def db(self):
        return "catalog_qe_" + self.label

    def add(self, rule, request, outcome):
        self.steps.append(Step((*FRAME, "qe." + rule), {**request, "$db": self.db}, outcome))

    def listed(self, name, exists):
        self.add("catalog", {"listCollections": 1, "nameOnly": True, "filter": {"name": name}},
                 cursor([{"name": name, "type": "collection"}] if exists else []))

    def inspect(self, opts, *, initial=False):
        uid = Bind("owner", Kind.UUID) if initial else Ref("owner", Kind.UUID)
        item = Contains({"name": RECORDS, "type": "collection", "info": Contains({"uuid": uid}),
                         "options": Contains({"encryptedFields": schema(opts)})})
        self.add("catalog", {"listCollections": 1, "nameOnly": False, "filter": {"name": RECORDS}}, cursor([item]))

    def create(self, opts):
        self.add("create", {"create": RECORDS, "encryptedFields": opts}, ok())
        self.inspect(opts, initial=True)

    def auxiliary(self):
        self.add("setup", {"createIndexes": RECORDS, "indexes": [
            {"key": {"__safeContent__": 1}, "name": "__safeContent___1"}]}, ok())
        for name in (ESC, ECOC):
            self.add("setup", {"create": name, "clusteredIndex": CLUSTER}, ok())
            self.listed(name, True)

    def queue(self, name, uuid):
        entry = Contains({"name": name, "type": "collection", "info": Contains({"uuid": uuid})})
        self.add("rename", {"listCollections": 1, "nameOnly": False, "filter": {"name": name}},
                 cursor([entry]))
        self.add("empty", {"find": name, "filter": {}}, cursor([], self.db + "." + name))

    def empty(self, *, interrupted=False):
        for name in (RECORDS, ESC, ECOC):
            self.listed(name, True)
            self.add("empty", {"find": name, "filter": {}}, cursor([], self.db + "." + name))
        self.listed(OLD_CACHE, False)
        if interrupted:
            self.queue(TEMP, Ref("originalQueue", Kind.UUID))
            self.queue(ECOC, Bind("replacementQueue", Kind.UUID, fresh=True))
        else:
            self.listed(TEMP, False)

    def finish(self):
        return History("qe_" + self.label, tuple(self.steps), "replica")


def declaration(label, opts):
    c = Catalog(label)
    c.create(opts)
    c.listed(OLD_CACHE, False)
    return c.finish()


def reject(label, opts, code=None, **options):
    c = Catalog("reject_" + label)
    c.add("invalid", {"create": RECORDS, "encryptedFields": opts, **options}, fail(code) if code else REJECT)
    for name in (RECORDS, ESC, ECOC):
        c.listed(name, False)
    return c.finish()


def compact(label, *, token=INERT, factor=None, information=False, accepted=True):
    c = Catalog("compact_" + label)
    opts = encrypted(**STATES)
    c.create(opts)
    c.auxiliary()
    c.empty()
    interrupted = type(token) is str
    if interrupted:
        c.queue(ECOC, Bind("originalQueue", Kind.UUID, fresh=True))
    request = {COMPACT: RECORDS, "compactionTokens": {} if token is None else {"private": token}}
    if factor is not None:
        request["anchorPaddingFactor"] = factor
    if information:
        request["encryptionInformation"] = {"type": 1, "schema": {c.db + "." + RECORDS: opts},
                                            "crudProcessed": False}
    c.add("compact" if accepted else "deny", request, ok(stats=statistics()) if accepted else REJECT)
    c.inspect(opts)
    c.empty(interrupted=interrupted)
    if not accepted and factor is not None:
        retry = {**request, "anchorPaddingFactor": 0.0 if factor < 0 else 1.0}
        c.add("compact", retry, ok(stats=statistics()))
        c.inspect(opts)
        c.empty()
    if interrupted:
        retry = {COMPACT: RECORDS, "compactionTokens": {"private": INERT}}
        c.add("resume", retry, ok(stats=statistics()))
        c.inspect(opts)
        c.empty()
    return c.finish()


STRING_QUERIES = ("prefix", "suffix", "substring", "prefixPreview", "suffixPreview", "substringPreview")


def unsupported_query(kind, array):
    c = Catalog("version_" + kind + ("_array" if array else ""))
    opts = encrypted(RANGE if kind == "rangePreview" else QUERY, array=array)
    queries = opts["fields"][0]["queries"]
    (queries[0] if array else queries)["queryType"] = kind
    c.add("query_version", {"create": RECORDS, "encryptedFields": opts}, REJECT)
    for name in (RECORDS, ESC, ECOC):
        c.listed(name, False)
    return c.finish()


def histories():
    yield declaration("equality", encrypted())
    for kind in (*STRING_QUERIES, "rangePreview"):
        for array in (False, True):
            yield unsupported_query(kind, array)
    legacy = Catalog("legacy_name")
    legacy.add("removed", {"create": RECORDS, "encryptedFields": encrypted(eccCollection=OLD_CACHE)}, REJECT)
    for name in (RECORDS, ESC, OLD_CACHE, ECOC):
        legacy.listed(name, False)
    yield legacy.finish()
    for array in (False, True):
        yield declaration("range_array" if array else "range", encrypted(RANGE, array=array, **STATES))
    for label, code, options in (("view", 6346401, {"viewOn": "source"}),
                                 ("series", 6346401, {"timeseries": {"timeField": "time"}}),
                                 ("capped", 6367301, {"capped": True, "size": 100000}),
                                 ("warn", 2, {"validationAction": "warn"}),
                                 ("off", 2, {"validationLevel": "off"}),
                                 ("moderate", 2, {"validationLevel": "moderate"})):
        yield reject(label, encrypted(), code, **options)
    for key, ext, parse, binding in (("escCollection", "esc", 7406900, 13049800),
                                     ("ecocCollection", "ecoc", 7406902, 13049801)):
        yield reject(ext + "_format", encrypted(**{key: "records." + ext}), parse)
        yield reject(ext + "_owner", encrypted(**{key: "enxcol_.wrong." + ext}), binding)
    for key, value in (("contention", Long(-1)), ("sparsity", Long(0)), ("sparsity", Long(5)),
                       ("precision", -1), ("trimFactor", -1)):
        yield reject(key + "_" + str(int(value)).replace("-", "minus"), encrypted({**RANGE, key: value}))
    yield compact("default")
    yield compact("zero", factor=0.0)
    yield compact("one", factor=1.0, information=True)
    yield compact("missing", token=None, accepted=False)
    yield compact("bad_type", token="not-binary", accepted=False)
    yield compact("below", factor=-0.01, accepted=False)
    yield compact("above", factor=1.01, accepted=False)


def lifecycle(label, fields, *, invalid=False):
    """Explicit helper options work without automatic client-side encryption."""
    db = Catalog("driver_" + label).db
    calls = []

    def event(command, absent=()):
        return {"name": next(iter(command)), "database": db, "command": Contains(command, absent)}

    def invoke(api, rule, events, opts=None, *, failure=False, **result):
        request = {"api": "mongoc_" + api, "database": db, "collection": RECORDS}
        if opts:
            request["opts"] = opts
        summary = {"success": not failure, "events": events, **result}
        if failure:
            summary["error"] = Contains({"domain": "server", "message": Kind.NONEMPTY})
        expect = Contains(summary, ("name",) if failure else ("error",))
        calls.append(Call(("client.monitor", rule), events[0]["name"], request, expect))

    def catalog(rows):
        invoke("database_find_collections_with_opts", "client.qe_catalog", [event({"listCollections": 1})],
               rows=Bag(rows))

    options = {"encryptedFields": fields}
    index = {"key": {"__safeContent__": 1}, "name": "__safeContent___1"}
    created = [event({"create": name, "clusteredIndex": CLUSTER}, ("encryptedFields",)) for name in (ESC, ECOC)]
    created.append(event({"create": RECORDS, **options}, ("clusteredIndex",)))
    rows = [Contains({"name": name, "type": "collection",
                      "options": Contains({"clusteredIndex": Contains(CLUSTER)})}) for name in (ESC, ECOC)]
    catalog([])
    if invalid:
        invoke("database_create_collection", "client.qe_abort", created, options, failure=True)
    else:
        created.append(event({"createIndexes": RECORDS, "indexes": [Contains(index)]}, ("encryptedFields",)))
        invoke("database_create_collection", "client.qe_create", created, options, name=RECORDS)
        rows.append(Contains({"name": RECORDS, "type": "collection",
                              "options": Contains({"encryptedFields": schema(fields)})}))
        indexes = [Contains(row, ("ns",)) for row in ({"name": "_id_", "key": {"_id": 1}}, index)]
        invoke("collection_find_indexes_with_opts", "client.index_list",
               [event({"listIndexes": RECORDS, "cursor": {}})], rows=Bag(indexes))
    catalog(rows)
    for _ in range(2):
        dropped = [event({"drop": name}, ("encryptedFields",)) for name in (ESC, ECOC, RECORDS)]
        invoke("collection_drop_with_opts", "client.qe_drop", dropped, options)
        catalog([])
    return ClientHistory("driver-qe_" + label, tuple(calls), "replica")


def clients():
    yield lifecycle("default", encrypted())
    yield lifecycle("explicit", encrypted(RANGE, array=True, **STATES))
    yield lifecycle("missing_id", missing("keyId"), invalid=True)
