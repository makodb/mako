"""Local-provider cases from the automatic data encryption keys tests."""

from dataclasses import replace

from . import classic, key_vault as vault, qe_explicit, qe_generated as generated, queryable as q
from .terms import Bind, Contains, Kind, Ref, TextIncludes, require


CREATE = "client.qe_prose_create"
MISSING = "client.qe_prose_missing"
INVALID = "client.qe_prose_key_type"
REJECT = "client.qe_prose_plaintext"
PAYLOAD = "client.qe_prose_ciphertext"
COLLECTION = "testing1"
FIELD = {"path": "ssn", "bsonType": "string"}
SAMPLE = "123-45-6789"
VALUE = Ref("encryptedSample", Kind.ENCRYPTED)


def insert(encrypted):
    document = {"ssn": VALUE if encrypted else SAMPLE}
    event = q.event({"insert": COLLECTION, "documents": [Contains(document)], "ordered": True})
    call = q.call(PAYLOAD if encrypted else REJECT, "mongoc_collection_insert_one", plain=True,
                  database=q.DB, collection=COLLECTION, document=document, events=[event],
                  result={"reply": Contains({"insertedCount": 1})})
    if encrypted:
        return call
    item = Contains({"index": 0, "code": 121, "errmsg": TextIncludes(("failed validation",))})
    reply = Contains({"insertedCount": 0, "writeErrors": [item]}, ("insertedId",))
    error = Contains({"domain": "server", "code": 121, "message": TextIncludes(("failed validation",))})
    return replace(call, expect=Contains({"success": False, "events": [event], "reply": reply, "error": error}))


def encrypt(uid):
    def op(method, **opts):
        return qe_explicit.explicit(method, PAYLOAD, **opts)

    return [op("encrypt_opts_new"), op("encrypt_opts_set_keyid", id=uid),
            op("encrypt_opts_set_algorithm", algorithm="Unindexed"),
            op("encrypt", command=q.lookup([uid])["command"].fields, value=SAMPLE,
               expect={"value": Bind(VALUE.name, VALUE.kind)}),
            op("encrypt_opts_destroy")]


def program(master, number):
    require(type(number) is int and 1 <= number <= 4, "unknown key creation example")
    steps = [q.plain(), *(replace(c, request={**c.request, "clientSlot": 1}) for c in vault.seed([])),
             *classic.configure(master, "local")]
    case, rule = {2: ("missing", MISSING), 3: ("bad-id", INVALID)}.get(number, ("single", CREATE))
    ids = () if number == 2 else (False,) if number == 3 else (None,)
    initial, fields, writes, keys = generated.prepared(ids)
    for entry in (*initial, *fields):
        entry.update(FIELD)
    make = generated.make(case, initial, fields, writes, collection=COLLECTION)
    steps.append(replace(make, rules=(rule,)))
    if number == 1:
        steps.append(insert(False))
    if number == 2:
        steps.append(q.call(MISSING, "mongoc_database_find_collections_with_opts",
                            database=q.DB, collection=COLLECTION, events=[q.event({"listCollections": 1})],
                            result={"rows": []}))
    if number == 4:
        steps.extend(encrypt(fields[0]["keyId"]))
        steps.append(insert(True))
    steps.append(classic.option("destroy"))
    read = vault.readback({"find": vault.COLL, "filter": {}, **vault.RC}, keys)
    steps.append(replace(read, rules=(generated.VERIFY,)))
    return q.finish("prose-create-" + str(number), steps)


def histories(inputs):
    _, master, _ = q.fixtures(inputs)
    return [program(master, i) for i in range(1, 5)]
