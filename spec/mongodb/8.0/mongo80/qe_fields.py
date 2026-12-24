"""Local map selection, decryption of existing inputs and range defaults."""

from dataclasses import replace

from . import qe_crud as crud, qe_explicit as x, qe_range as r, queryable as q
from .terms import Contains, Kind, Long, require


MAP = "client.qe_field_map"
EXISTING = "client.qe_existing"
EMPTY = {"fields": []}
MAPPED = {q.NAMESPACE: EMPTY}
UNINDEXED = "encryptedUnindexed"
DECRYPT = "DecryptExistingData"
LOCAL = "EncryptedFields-vs-EncryptedFieldsMap"
DEFAULTS = "EncryptedFieldsMap-defaults"
PLAIN = "NoEncryption"
CASES = (DECRYPT, LOCAL, DEFAULTS, PLAIN)


class LongTrim(r.Domain):
    """The WrongType fixture spells trimFactor as int64. The C setter takes int32."""

    def fields(self):
        fields = super().fields()
        fields["fields"][0]["queries"]["trimFactor"] = Long(1)
        return fields


class DefaultRange(r.Domain):
    def options(self):
        return {"min": self.value(0), "max": self.value(200)}


def default_range(inputs):
    """Omit both trim factor and sparsity for the schema and explicit operations."""
    d = DefaultRange("Int")
    values = q.vault.decoded(inputs[0]["examples"]["range"])
    tags = values["tags"]
    require(Kind.ENCRYPTED.accepts(values["query"]) and len(tags) == 2 and
            all(len(group) == 2 and all(Kind.BINARY.accepts(t) and len(t.data) == 32 for t in group)
                for group in tags), "default range fixture")
    plan = crud.program(d, "InsertFind", inputs, tags=tags)
    calls = tuple(replace(s, rules=("client.range_defaults",)) if x.SETUP in s.rules else s for s in plan.steps)
    return replace(plan, steps=calls, name="qe-range-defaults")


def document(inputs, case):
    record = inputs[0]["examples"]
    if case == PLAIN:
        return {"_id": 1, "foo": "bar"}
    require(case in (LOCAL, DECRYPT, DEFAULTS), "unknown schema example")
    value = q.vault.decoded(record["mapped" if case == DEFAULTS else "unindexed"])
    require(Kind.ENCRYPTED.accepts(value), "expected public encrypted document")
    return {"_id": 1, "foo" if case == DEFAULTS else UNINDEXED: value}


def schema(case):
    if case == LOCAL:
        return q.FIELDS
    if case == PLAIN:
        return EMPTY
    return None


def create(case):
    if schema(case) is not None:
        return q.create(schema(case))
    return q.call(MAP, "mongoc_database_create_collection", database=q.DB, collection=q.COLL,
                  opts={}, plain=True, events=[q.event({"create": q.COLL})], result={"name": q.COLL})


def insert(doc, case):
    cmd = {"insert": q.COLL, "documents": [doc], "ordered": True}
    events = []
    if case == PLAIN:
        events.append(q.event({"listCollections": 1, "filter": {"name": q.COLL}}))
    if case == DEFAULTS:
        cmd["encryptionInformation"] = q.schema(EMPTY)
    events.append(q.event(cmd))
    return q.call(MAP, "mongoc_collection_insert_one", database=q.DB, collection=q.COLL,
                  document=doc, plain=case == DECRYPT, events=events,
                  result={"reply": Contains({"insertedCount": 1})})


def application(case):
    row = Contains({"_id": 1, UNINDEXED: "value123"})
    events = []
    if case == DECRYPT:
        events.append(q.event({"listCollections": 1, "filter": {"name": q.COLL}}))
    predicate = {"_id": 1}
    events.extend([q.event({"find": q.COLL, "filter": predicate}), q.vault_metadata(), q.lookup([q.SECOND])])
    return q.call(EXISTING, "mongoc_collection_find_with_opts", database=q.DB, collection=q.COLL,
                  filter=predicate, result={"rows": [row]}, events=events)


def program(inputs, case):
    _, master, _ = q.fixtures(inputs)
    doc = document(inputs, case)
    steps = [q.plain()]
    if case in (DECRYPT, LOCAL):
        key = q.vault.decoded(inputs[0]["examples"]["key"])
        require(key["_id"] == q.SECOND and key["masterKey"] == {"provider": "local"}, "unindexed key")
        steps.extend(q.seed([key]))
    steps.append(create(case))
    if case == DECRYPT:
        steps.append(insert(doc, case))
    steps.extend(q.configure(master, MAPPED if case in (LOCAL, DEFAULTS) else None))
    if case != DECRYPT:
        steps.append(insert(doc, case))
    if case in (DECRYPT, LOCAL):
        steps.append(application(case))
    steps.append(replace(q.find({}, [doc], plain=True), rules=(MAP,)))
    return q.finish("field-" + case.lower(), steps)


def histories(inputs):
    return [default_range(inputs), *(program(inputs, case) for case in CASES),
            x.wrong_bound(LongTrim("Int"), inputs, field_case=True)]
