"""Schema lookup and published binary decoding examples on a private client."""

from dataclasses import replace

from . import classic as c, classic_live as local, qe_equality, qe_validator, queryable as q
from .terms import Bag, Contains, Kind, TextIncludes, require


LOCAL = "localSchema"
MALFORMED = "malformedCiphertext"
NONE = "noSchema"
COLL = "unencrypted"
INVALID = "JSON schema keyword 'required' is only allowed with a remote schema"
TITLES = ("Wrong subtype", "Empty data", "Malformed data")
ERRORS = (None, "malformed ciphertext", qe_equality.NO_KEYS)
LOOKUP = "client.classic_schema"
DECODE = "client.classic_decode"


def label(file, index=0):
    return "classic-special-" + file.lower() + "-" + str(index)


def row(value):
    return {"_id": 1, c.FIELD: value}


def records(values):
    require(len(values) == len(TITLES), "three published values")
    return [{"_id": uid, c.FIELD: value} for uid, value in enumerate(values, 1)]


def metadata(coll, docs):
    return [q.event({"listCollections": 1, "filter": {"name": coll}}),
            q.event({"insert": coll, "documents": docs, "ordered": True})]


def create(coll):
    return q.call(LOOKUP, "mongoc_database_create_collection", database=q.DB, collection=coll, plain=True,
                  opts={}, events=[q.event({"create": coll})], result={"name": coll})


def insert(coll, raw, *, mapped=False):
    events = metadata(coll, [raw])
    return q.call(LOOKUP, "mongoc_collection_insert_one", database=q.DB, collection=coll, document=raw,
                  events=events[1:] if mapped else events, result={"reply": Contains({"insertedCount": 1})})


def unmapped(master):
    doc = {"_id": 1}
    read = q.call(LOOKUP, "mongoc_collection_find_with_opts", database=q.DB, collection=COLL, plain=True,
                  filter={}, events=[q.event({"find": COLL, "filter": {}})], result={"rows": [doc]})
    return q.finish(label(NONE), [q.plain(), create(COLL), *q.configure(master), insert(COLL, doc), read])


def mapped(key, master, value):
    uid = key["_id"]
    schema = qe_validator.schema()
    require(uid == c.DEFAULT_ID, "local key for the mapped namespace")
    steps = [q.plain(), create(q.COLL), *q.seed([key]), *q.configure(master, schema_map={q.NAMESPACE: schema}),
             *c.configure(master, "local"), *c.encrypt(uid, "string0", value, initial=True), c.option("destroy"),
             insert(q.COLL, row(value), mapped=True),
             replace(q.find({"_id": 1}, [row("string0")], keys=[uid]), rules=(LOOKUP,)),
             replace(q.find({}, [row(value)], plain=True), rules=(LOOKUP,))]
    return q.finish(label(LOCAL), steps)


def decode(master, records, index):
    query = {"_id": index + 1}
    error = ERRORS[index]
    read = replace(q.find(query, [records[index]]), rules=(DECODE,))
    if error:
        events = [q.event({"find": q.COLL, "filter": query})]
        if index == 2:
            events.append(q.lookup([Kind.UUID]))
        issue = Contains({"clientEncryptionError": True, "message": TextIncludes((error,))})
        read = replace(read, request={**read.request, "observeEncryptionError": True},
                       expect=Contains({"success": False, "rows": [], "error": issue, "events": events}))
    final = replace(q.find({}, Bag(records), plain=True), rules=(DECODE,))
    return q.finish(label(MALFORMED, index),
                    [q.plain(), local.plain_docs(records), *local.configure(master, qe_validator.schema()), read, final])


def histories(inputs):
    key, master, first = c.Provider(c.LOCAL).fixtures(inputs)
    values = q.vault.decoded(inputs[0]["classicSpecial"]["malformed"])
    require([v.subtype for v in values] == [0, 6, 6], "published value types")
    return [unmapped(master), mapped(key, master, first),
            *(decode(master, records(values), i) for i in range(len(TITLES)))]
