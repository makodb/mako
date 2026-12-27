"""Equality and unindexed field semantics shared by the automatic and explicit checks."""

from dataclasses import dataclass, replace

from . import qe_crud as crud, qe_explicit as x, qe_fields as f, queryable as q
from .terms import Bag, Bind, Contains, IfPresent, Kind, Long, Millis, Ref, TextIncludes, ok, require


INDEXED = "InsertFind-Indexed"
UNINDEXED = "InsertFind-Unindexed"
ALIAS = "InsertFind-keyAltName"
VALIDATOR = "EncryptedFields-vs-jsonSchema"
FIND_MODIFY = "FindOneAndUpdate"
UPDATE = "Update"
DELETE = "Delete"
MISSING = "MissingKey"
INT = "poc-queryable-encryption"
FILES = (INDEXED, UNINDEXED, ALIAS, VALIDATOR, FIND_MODIFY, UPDATE, DELETE, MISSING, INT)
WRITES = (FIND_MODIFY, UPDATE, DELETE)
NO_KEYS = "not all keys requested were satisfied"
VALIDATION = {"$jsonSchema": {"properties": {}, "bsonType": "object"}}
INVOKE = "client.qe_explicit"
SEND = "client.qe_equality"
WRITE = "client.qe_equality_write"
FINAL = "client.qe_equality_result"
NO_KEY = "client.qe_missing_key"
ALT = "client.qe_alt"
INVALID = "client.qe_alt_reject"


def fixture(inputs):
    vectors = q.vault.decoded(inputs[0]["equality"])
    require(all(Kind.ENCRYPTED.accepts(val) for val in vectors["queries"].values())
            and all(Kind.BINARY.accepts(tag) and len(tag.data) == 32 for tag in vectors["tags"].values())
            and vectors["tags"]["123"] == q.TAG, "invalid equality vectors")
    return vectors


@dataclass(frozen=True)
class Case:
    file: str
    index: int = 0

    def __post_init__(self):
        count = 2 if self.file in (UNINDEXED, ALIAS, FIND_MODIFY, UPDATE, MISSING) else 1
        require(self.file in FILES and type(self.index) is int and 0 <= self.index < count, "equality example")

    @property
    def source(self):
        return ("unified/" + INT if self.file == INT else q.vault.ROOT + "fle2v2-" + self.file) + ".json"

    @property
    def label(self):
        return "equality-" + self.file.lower() + "-" + str(self.index)

    @property
    def path(self):
        if self.file == INT:
            return "encryptedInt"
        return f.UNINDEXED if self.file == UNINDEXED or self.file == MISSING and self.index else q.INDEXED

    @property
    def fields(self):
        if self.file in (INT, ALIAS):
            item = q.FIELDS["fields"][0]
            return {"fields": [{**item, "path": self.path, "bsonType": "int" if self.file == INT else "string"}]}
        return q.FIELDS

    @property
    def original(self):
        if self.file == INT:
            return 11
        if self.file in WRITES or self.file == UNINDEXED:
            return "value123"
        return "123"

    def keys(self, inputs):
        if self.file == MISSING:
            return []
        if self.file == UNINDEXED:
            return [q.vault.decoded(inputs[0]["examples"]["key"])]
        key, _, _ = q.fixtures(inputs)
        if self.file == ALIAS:
            key = {**key, "keyAltNames": ["altname"]}
        if self.file == INT:
            at = Millis(1641024000000)
            key = {**key, "creationDate": at, "updateDate": at, "status": 1}
        return [key]

    @property
    def changed(self):
        return self.file == INT or self.file in (FIND_MODIFY, UPDATE) and self.index == 1

    def before(self):
        return {"_id": 1, self.path: self.original}

    def after(self):
        if self.file == DELETE:
            return []
        if self.changed:
            return [{"_id": 1, self.path: 22 if self.file == INT else "value456"}]
        if self.file in WRITES:
            return [{**self.before(), "foo": "bar"}]
        return [self.before()]

    def raw(self, inputs):
        tags = fixture(inputs)["tags"]
        rows = []
        for row in self.after():
            extra = {} if self.path == f.UNINDEXED else {q.SAFE: [tags[str(row[self.path])]]}
            rows.append({**row, self.path: Kind.ENCRYPTED, **extra})
        return rows

    def lookup(self):
        if self.file == ALIAS:
            predicate = {"$or": [{"_id": {"$in": []}}, {"keyAltNames": {"$in": ["altname"]}}]}
            return q.event({"find": q.vault.COLL, "filter": predicate, "$db": q.vault.DB, **q.vault.RC}, q.vault.DB)
        return q.lookup([q.SECOND if self.path == f.UNINDEXED else q.FIRST])


def cases():
    for file in FILES:
        yield Case(file)
        if file in (UNINDEXED, ALIAS, FIND_MODIFY, UPDATE, MISSING):
            yield Case(file, 1)


def explicit(method, **args):
    return x.explicit(method, INVOKE, **args)


def opts(case, *, query=False, contention=0, unconverted=False):
    indexed = case.path != f.UNINDEXED
    yield explicit("encrypt_opts_new")
    if unconverted:
        require(case.file == ALIAS, "alternate name case")
        yield explicit("encrypt_opts_set_keyaltname", keyAltName="altname")
    else:
        yield explicit("encrypt_opts_set_keyid", id=q.FIRST if indexed else q.SECOND)
    yield explicit("encrypt_opts_set_algorithm", algorithm="Indexed" if indexed else "Unindexed")
    if indexed:
        yield explicit("encrypt_opts_set_contention_factor", contention=Long(contention))
    if query:
        require(indexed, "cannot query an unindexed field")
        yield explicit("encrypt_opts_set_query_type", queryType="equality")


def encrypt(case, slot, value, *, first=False):
    lookup = q.lookup([q.FIRST]) if case.file == ALIAS else case.lookup()
    cmd = lookup["command"].fields if first else None
    return explicit("encrypt", value=value, command=cmd, expect={"value": Bind(slot, Kind.ENCRYPTED)})


def expression(case, slot):
    return {case.path: {"$eq": Ref(slot, Kind.ENCRYPTED)}}


def create(case):
    op = q.create(case.fields)
    if case.file == VALIDATOR:
        req = {**op.request, "opts": {**op.request["opts"], "validator": VALIDATION}}
        commands = list(op.expect.fields["events"])
        commands[2] = q.event({"create": q.COLL, **req["opts"]})
        return replace(op, request=req, expect=Contains({**op.expect.fields, "events": commands}, ("error",)))
    return op


def seed(case, inputs):
    keys = case.keys(inputs)
    if keys:
        yield from q.seed(keys)
    else:
        op, = q.vault.seed([])
        yield replace(op, rules=(NO_KEY,), request={**op.request, "clientSlot": 1})
    yield create(case)
    if case.file == MISSING:
        doc = {"_id": 2, f.UNINDEXED: q.vault.decoded(inputs[0]["examples"]["unindexed"])}
        yield replace(f.insert(doc, f.DECRYPT), rules=(NO_KEY,))


def insert(case):
    doc = {"_id": 1, case.path: Ref("inserted", Kind.ENCRYPTED)}
    op = q.insert(doc, case.fields, remote=case.file != ALIAS)
    if case.file == UNINDEXED:
        events = [op.expect.fields["events"][0], q.event({"insert": q.COLL, "documents": [doc], "ordered": True})]
        op = replace(op, expect=Contains({**op.expect.fields, "events": events}, ("error",)))
    return replace(op, rules=(SEND,))


def read(case, query, rows, *, keys=False, encrypted=False):
    cmd = {"find": q.COLL, "filter": query}
    if encrypted:
        cmd["encryptionInformation"] = q.schema(case.fields)
    events = [q.event(cmd)]
    if keys:
        key = q.SECOND if case.path == f.UNINDEXED else q.FIRST
        events.extend((q.vault_metadata(), q.lookup([key])))
    return q.call(SEND if encrypted else FINAL, "mongoc_collection_find_with_opts", database=q.DB,
                  collection=q.COLL, filter=query, events=events, result={"rows": [Contains(row) for row in rows]})


def change(case):
    query = expression(case, "predicate")
    req = {"filter": query}
    events = []
    if case.file == INT:
        api = "replace_one"
        req["update"] = {case.path: Ref("new", Kind.ENCRYPTED)}
    elif case.file != DELETE:
        api = "update_one" if case.file == UPDATE else "find_and_modify_with_opts"
        update = {case.path: Ref("new", Kind.ENCRYPTED)} if case.changed else {"foo": "bar"}
        req["update"] = {"$set": update}
    else:
        api = "delete_one"
    cmd = crud.command(UPDATE if case.file == INT else case.file, query, req.get("update"))
    if case.file == FIND_MODIFY:
        reply = ok(value=Contains(case.before()))
        events = [q.vault_metadata(), q.lookup([q.FIRST])]
    elif case.file == DELETE:
        reply = Contains({"deletedCount": 1})
    else:
        op, = cmd["updates"]
        cmd["updates"] = [Contains({**op, "multi": IfPresent(False), "upsert": IfPresent(False)})]
        reply = Contains({"matchedCount": 1, "modifiedCount": 1, "upsertedCount": 0}, ("upsertedId",))
    cmd["encryptionInformation"] = q.schema(case.fields)
    return q.call(WRITE, "mongoc_collection_" + api, database=q.DB, collection=q.COLL, **req,
                  events=[q.event(cmd), *events], result={"reply": reply})


def alias_fields(case):
    field, = case.fields["fields"]
    return {"fields": [{k: val for k, val in field.items() if k != "keyId"} | {"keyAltName": "altname"}]}


def translate(case, *, unconverted=False):
    names = (*q.state().values(), q.COLL)
    yield q.call(ALT, "mongoc_collection_drop_with_opts", database=q.DB, collection=q.COLL,
                 events=[q.event({"drop": name}) for name in names])
    create_call = q.create(case.fields, plain=False)
    events = list(create_call.expect.fields["events"])
    if unconverted:
        events = [*events[:2], q.vault_metadata(), case.lookup(),
                  q.event({"create": q.COLL, "encryptedFields": alias_fields(case)})]
        call = q.call(INVALID, "mongoc_database_create_collection", database=q.DB, collection=q.COLL,
                      opts={}, events=events)
        error = Contains({"domain": "server", "code": 40415, "message": TextIncludes(("keyAltName",))})
        yield replace(call, expect=Contains({"success": False, "events": events, "error": error}, ("name",)))
        rows = Bag([Contains({"name": name}) for name in q.state().values()])
        yield q.call(INVALID, "mongoc_database_find_collections_with_opts", database=q.DB, collection=q.COLL,
                     plain=True, events=[q.event({"listCollections": 1})], result={"rows": rows})
        return
    yield q.call(ALT, "mongoc_database_create_collection", database=q.DB, collection=q.COLL,
                 opts={}, events=events, result={"name": q.COLL})
    rows = [Contains({"name": q.INDEX["name"], "key": q.INDEX["key"]}), Contains({"name": "_id_", "key": {"_id": 1}})]
    yield q.call(ALT, "mongoc_collection_find_indexes_with_opts", database=q.DB, collection=q.COLL, plain=True,
                 events=[q.event({"listIndexes": q.COLL, "cursor": {}})], result={"rows": Bag(rows)})


def missing(case, inputs, master):
    if case.index:
        events = [q.event({"listCollections": 1, "filter": {"name": q.COLL}}), q.event({"find": q.COLL, "filter": {}}),
                  q.vault_metadata(), case.lookup()]
        predicate = Contains({"success": False, "events": events, "rows": [],
                              "error": Contains({"message": TextIncludes((NO_KEYS,))})})
        call = q.call(NO_KEY, "mongoc_collection_find_with_opts", database=q.DB, collection=q.COLL,
                      filter={}, events=events)
        yield replace(call, expect=predicate)
    else:
        yield from configure(master)
        yield from opts(case)
        failed = encrypt(case, "never", case.original, first=True)
        predicate = Contains({"events": failed.expect.fields["events"], "success": False,
                              "error": Kind.POSITIVE, "clientEncryptionError": True,
                              "message": TextIncludes((NO_KEYS,))}, ("value",))
        yield replace(failed, rules=(NO_KEY,), request={**failed.request, "observeEncryptionError": True}, expect=predicate)
        yield explicit("encrypt_opts_destroy")
        yield explicit("destroy")
    doc = {"_id": 2, f.UNINDEXED: q.vault.decoded(inputs[0]["examples"]["unindexed"])}
    yield replace(q.find({}, [doc], plain=True), rules=(NO_KEY,))


def configure(master):
    for op in x.configure(master):
        yield replace(op, rules=(INVOKE,))


def ordinary(case, inputs, master):
    yield from configure(master)
    yield from opts(case)
    yield encrypt(case, "inserted", case.original, first=True)
    yield insert(case)
    if case.changed:
        yield encrypt(case, "new", case.after()[0][case.path])
    if case.path != f.UNINDEXED:
        yield explicit("encrypt_opts_set_query_type", queryType="equality")
        yield encrypt(case, "predicate", case.original)
        if case.file == INT:
            yield encrypt(case, "second", 22)
    yield explicit("encrypt_opts_destroy")
    yield explicit("destroy")
    if case.file in WRITES or case.file == INT:
        yield change(case)
    if case.file == INT:
        yield read(case, expression(case, "second"), case.after(), keys=True, encrypted=True)
    elif case.file == UNINDEXED:
        yield read(case, {"_id": 1}, case.after(), keys=True)
    elif case.file not in WRITES:
        yield read(case, expression(case, "predicate"), case.after(), keys=True, encrypted=True)
    else:
        yield read(case, {"_id": 1}, case.after(), keys=case.file == UPDATE)
    yield replace(q.find({}, case.raw(inputs), plain=True), rules=(FINAL,))


def program(case, inputs):
    require(not (case.file == UNINDEXED and case.index), "automatic unindexed query rejection")
    _, master, _ = q.fixtures(inputs)
    fields_map = None
    steps = [q.plain(), *seed(case, inputs)]
    if case.file == ALIAS:
        op = q.vault.lookup(case.keys(inputs), 1, by_name=True)
        steps.extend([*configure(master), replace(op, rules=(ALT,), request={**op.request, "clientSlot": 1}),
                      explicit("destroy")])
        fields_map = {q.NAMESPACE: case.fields}
    steps.extend(q.configure(master, fields_map))
    if case.file == ALIAS and case.index:
        steps.extend(translate(case))
    elif case.file == MISSING:
        steps.extend(missing(case, inputs, master))
    else:
        steps.extend(ordinary(case, inputs, master))
    return q.finish(case.label, steps)


def untranslated(inputs):
    case = Case(ALIAS)
    _, master, _ = q.fixtures(inputs)
    steps = [q.plain(), *seed(case, inputs), *configure(master), *opts(case, unconverted=True)]
    result = Contains({"success": False, "events": [], "clientEncryptionError": True, "error": Kind.POSITIVE,
                       "message": TextIncludes(("cannot set both key alt name and index type",))}, ("value",))
    op = x.explicit("encrypt", INVALID, value=case.original, observeEncryptionError=True)
    yield q.finish("equality-untranslated-encrypt",
                   [*steps, replace(op, expect=result), explicit("encrypt_opts_destroy"), explicit("destroy")])
    mapping = {q.NAMESPACE: alias_fields(case)}
    yield q.finish("equality-untranslated-create",
                   [q.plain(), *seed(case, inputs), *q.configure(master, mapping), *translate(case, unconverted=True)])


def histories(inputs):
    cases_with_explicit_api = (c for c in cases() if not (c.file == UNINDEXED and c.index))
    return [*(program(case, inputs) for case in cases_with_explicit_api), *untranslated(inputs)]
