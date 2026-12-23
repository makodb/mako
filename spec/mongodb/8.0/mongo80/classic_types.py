"""BSON type admissibility for explicit field encryption and stored values."""

from dataclasses import replace

from . import classic as c, decimal128, queryable as q
from .terms import (Bag, Binary, Bind, BsonLimit, Code, Contains, DBPointer, Kind, Long, Millis, ObjectId, Ref,
                    Regex, Symbol, TextIncludes, Timestamp, Undefined, require)


OID = ObjectId(bytes.fromhex("aa" * 12))
JS = "var x = 1;"
PUBLIC = {"objectId": OID, "symbol": Symbol("test"), "int": 123, "double": 1.23, "decimal": decimal128.parse("1.23"),
          "binData": Binary(bytes(3)), "javascript": Code(JS), "javascriptWithScope": Code(JS, {}),
          "object": {}, "timestamp": Timestamp((123 << 32) + 456), "regex": Regex("test"), "date": Millis(123),
          "minKey": BsonLimit.MIN_KEY, "maxKey": BsonLimit.MAX_KEY, "undefined": Undefined(), "array": [],
          "bool": True, "null": None}
NEVER = ("null", "undefined", "minKey", "maxKey")
RANDOM_ONLY = ("double", "decimal", "bool", "array", "object", "javascriptWithScope")
EXTRA = {"long": Long(123), "dbPointer": DBPointer("example.records", OID), "string": "string0"}
ACCEPT = "client.classic_type"
REJECT = "client.classic_type_error"
READBACK = "client.classic_type_state"


def reason(name, randomized):
    require(name in PUBLIC or name in EXTRA or name == "encrypted", "unknown field encryption type")
    if name == "encrypted":
        return "BSON binary subtype 6 is invalid for encryption"
    if name in NEVER:
        return "BSON type invalid for encryption"
    if not randomized and name in RANDOM_ONLY:
        return "BSON type invalid for deterministic encryption"
    return None


def label(randomized):
    return "classic-types-" + ("random" if randomized else "deterministic")


def steps(inputs, randomized):
    key, master, ciphertext = c.Provider(c.LOCAL).fixtures(inputs)
    yield q.plain()
    yield from q.seed([key])
    yield from q.configure(master)
    yield from c.configure(master, "local")
    yield c.option("encrypt_opts_new")
    yield c.option("encrypt_opts_set_keyid", id=key["_id"])
    yield c.option("encrypt_opts_set_algorithm", algorithm=c.RANDOM if randomized else c.DETERMINISTIC)
    plain, encrypted = [], []
    for name, value in {**PUBLIC, **EXTRA, "encrypted": ciphertext}.items():
        error = reason(name, randomized)
        if error:
            op = c.api.explicit("encrypt", REJECT, value=value, observeEncryptionError=True)
            expect = Contains({"success": False, "clientEncryptionError": True, "error": Kind.POSITIVE, "events": [],
                               "message": TextIncludes((error,))}, ("value",))
            yield replace(op, expect=expect)
            continue
        find = q.lookup([key["_id"]])["command"].fields if not plain else None
        identifier = "type_" + name
        chosen = Ref(identifier, Kind.ENCRYPTED)
        yield c.api.explicit("encrypt", ACCEPT, command=find, value=value,
                             expect={"value": Bind(identifier, Kind.ENCRYPTED)})
        plain.append({"_id": name, "value": value})
        encrypted.append({"_id": name, "value": chosen})
    yield c.option("encrypt_opts_destroy")
    for record, stored in zip(plain, encrypted, strict=True):
        yield c.api.explicit("decrypt", ACCEPT, value=stored["value"], expect={"value": record["value"]})
    yield c.option("destroy")
    command = {"insert": q.COLL, "documents": encrypted, "ordered": True}
    yield q.call(READBACK, "mongoc_collection_insert_many", database=q.DB, collection=q.COLL, documents=encrypted,
                 plain=True, events=[q.event(command)], result={"reply": Contains({"insertedCount": len(plain)})})
    app = q.find({}, Bag(plain), keys=[key["_id"]])
    yield replace(app, rules=(READBACK,), expect=replace(app.expect, fields={**app.expect.fields,
                  "events": [c.metadata(), *app.expect.fields["events"]]}))
    yield replace(q.find({}, Bag(encrypted), plain=True), rules=(READBACK,))


def histories(inputs):
    return [q.finish(label(mode), list(steps(inputs, mode))) for mode in (False, True)]
