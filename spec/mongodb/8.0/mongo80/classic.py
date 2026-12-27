"""Field-level encryption with public local-provider and named-provider examples."""

from base64 import b64decode
from dataclasses import dataclass, replace

from . import key_vault as v, qe_explicit as api, queryable as q, vault_explicit as x
from .terms import Binary, Bind, Contains, Kind, Ref, require


LOCAL = "localKMS"
NAMED = "namedKMS"
FIELD = "encrypted_string"
RANDOM = "AEAD_AES_256_CBC_HMAC_SHA_512-Random"
DETERMINISTIC = x.DETERMINISTIC
CONFIG = "client.classic_local"
CIPHER = "client.classic_value"
INSERT = "client.classic_insert"
VERIFY = "client.classic_verify"
DEFAULT_ID = Binary(bytes(16), 4)


def property_rule(uid, *, randomized=False, bson="string"):
    spec = {"algorithm": RANDOM if randomized else DETERMINISTIC, "keyId": [uid]}
    if bson:
        spec["bsonType"] = bson
    return {"encrypt": spec}


def configure(master, provider):
    for op in v.initialize(master, provider=provider):
        yield replace(op, rules=(CONFIG,), request={**op.request, "clientSlot": 1})


def option(name, **args):
    return api.explicit(name, CIPHER, **args)


def encrypt(uid, value, expected, *, randomized=False, initial=False):
    yield option("encrypt_opts_new")
    yield option("encrypt_opts_set_keyid", id=uid)
    yield option("encrypt_opts_set_algorithm", algorithm=RANDOM if randomized else DETERMINISTIC)
    command = q.lookup([uid])["command"].fields if initial else None
    yield option("encrypt", command=command, value=value, expect={"value": expected})
    yield option("encrypt_opts_destroy")


def create(schema):
    opts = {"validator": {"$jsonSchema": schema}}
    return q.call(CONFIG, "mongoc_database_create_collection", database=q.DB, collection=q.COLL,
                  plain=True, opts=opts, events=[q.event({"create": q.COLL, **opts})], result={"name": q.COLL})


def metadata():
    return q.event({"listCollections": 1, "filter": {"name": q.COLL}})


def insert(doc):
    event = q.event({"insert": q.COLL, "documents": [doc], "ordered": True})
    return q.call(INSERT, "mongoc_collection_insert_one", database=q.DB, collection=q.COLL, document=doc,
                  events=[metadata(), event], result={"reply": Contains({"insertedCount": 1})})


@dataclass(frozen=True)
class Provider:
    file: str

    def __post_init__(self):
        require(self.file in (LOCAL, NAMED), "local field encryption scenario")

    @property
    def named(self):
        return self.file == NAMED

    @property
    def label(self):
        return "classic-" + self.file.lower()

    @property
    def provider(self):
        return x.SECOND if self.named else "local"

    def fixtures(self, inputs):
        row, = inputs
        record = row["classic"]["named" if self.named else "local"]
        key = v.decoded(record["key"])
        master = Binary(b64decode(record.get("master", row["local"]), validate=True))
        value = v.decoded(record["expected"])
        require(key["masterKey"] == {"provider": self.provider} and Kind.UUID.accepts(key["_id"])
                and type(key["status"]) is int and key["status"] == 0 and len(master.data) == 96
                and Kind.ENCRYPTED.accepts(value), "local provider example")
        return key, master, value

    def schema(self, uid):
        fields = {FIELD: property_rule(uid)}
        if not self.named:
            fields["random"] = property_rule(uid, randomized=True)
        return {"bsonType": "object", "properties": fields}

    def document(self):
        row = {"_id": 1, FIELD: "string0"}
        if not self.named:
            row["random"] = "abc"
        return row

    def raw(self, value, randomized):
        row = {"_id": 1, FIELD: value}
        if not self.named:
            row["random"] = randomized
        return row

    def program(self, inputs):
        key, master, value = self.fixtures(inputs)
        uid = key["_id"]
        steps = [q.plain(), *q.seed([key]), create(self.schema(uid)), *q.configure(master, provider=self.provider),
                 *configure(master, self.provider), *encrypt(uid, "string0", value, initial=True)]
        if self.named:
            earlier = v.decoded(inputs[0]["classic"]["named"]["additional"])
            steps.append(option("decrypt", value=earlier, expect={"value": "foobar"}))
        else:
            steps.extend(encrypt(uid, "abc", Bind("random", Kind.ENCRYPTED), randomized=True))
        raw = self.raw(value, Ref("random", Kind.ENCRYPTED))
        steps.extend([option("destroy"), insert(raw),
                      replace(q.find({"_id": 1}, [self.document()], keys=[uid]), rules=(VERIFY,)),
                      replace(q.find({}, [raw], plain=True), rules=(VERIFY,))])
        return q.finish(self.label, steps)


def histories(inputs):
    return [Provider(file).program(inputs) for file in (LOCAL, NAMED)]
