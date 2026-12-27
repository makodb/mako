"""Explicit local encryption and key creation from the published C inputs."""

from base64 import b64decode
from dataclasses import replace

from . import key_vault as v
from .client import Call
from .terms import Binary, Contains, Kind, require


CREATE = "createDataKey"
NAMED = "namedKMS-createDataKey"
EXPLICIT = "namedKMS-explicit"
CACHE = "keyCache"
TESTS = {CREATE: tuple(range(5, 11)), NAMED: (4,), EXPLICIT: (0, 1), CACHE: (0,)}
ALT = "local:name1"
SECOND = "local:name2"
DETERMINISTIC = "AEAD_AES_256_CBC_HMAC_SHA_512-Deterministic"
CHOOSE = "client.vault_options"
BAD = "client.vault_short"
CRYPTO = "client.vault_explicit"
EXPIRE = "client.vault_expiration"
PAUSE = "mongoc_usleep_default_impl"


def create(master, material, i):
    provider = ALT if i == 4 else "local"
    names = {6: [], 7: [v.PRIMARY], 8: ["abc", "def"]}.get(i)
    raw = v.decoded(material[i - 9]) if i in (9, 10) else None
    if raw is not None:
        require(Kind.BINARY.accepts(raw) and len(raw.data) == (96 if i == 9 else 84), "wrong custom key input")
    steps = v.setup([], master, provider=provider)
    calls, doc = v.generated(0, names=names, provider=provider, material_input=raw)
    for op in calls:
        if op.command and i == 10:
            result = Contains({"events": [], "success": False, "clientEncryptionError": True}, ("id",))
            steps.append(replace(op, rules=(BAD,), command=None, expect=result))
        else:
            steps.append(replace(op, rules=(*op.rules, CHOOSE)))
    if i == 8:
        pipeline = [{"$project": v.PROJECT}, *v.SORT_NAMES[1:]]
        steps.append(v.readback({"aggregate": v.COLL, "pipeline": pipeline, "cursor": {}},
                                [{v.NAMES: n} for n in sorted(names)]))
    steps.append(v.readback({"find": v.COLL, "filter": {}, **v.RC}, [] if i == 10 else [doc]))
    return steps


def key_find(key, *, alternate=False):
    query = {"$or": [{"_id": {"$in": [] if alternate else [key["_id"]]}},
                     {v.NAMES: {"$in": key[v.NAMES] if alternate else []}}]}
    return {"find": v.COLL, "filter": query, "$db": v.DB, **v.RC}


def fixture(record, provider):
    key, = v.decoded(record["documents"])
    master = Binary(b64decode(record["master"], validate=True))
    value = v.decoded(record["ciphertext"])
    require(len(master.data) == 96 and key["masterKey"] == {"provider": provider}
            and Kind.UUID.accepts(key["_id"]) and Kind.BINARY.accepts(key["keyMaterial"])
            and type(value) is Binary and value.subtype == 6 and value.data, "explicit input")
    return key, master, value


def explicit(record, i):
    key, master, value = fixture(record, SECOND)
    steps = v.setup([key], master, provider=SECOND)
    if i == 0:
        steps.extend([v.call("encrypt_opts_new", CRYPTO),
                      v.call("encrypt_opts_set_algorithm", CRYPTO, algorithm=DETERMINISTIC),
                      v.call("encrypt_opts_set_keyaltname", CRYPTO, keyAltName=SECOND),
                      v.call("encrypt", CRYPTO, value="foobar", command=key_find(key, alternate=True),
                             expect={"value": value}),
                      v.call("encrypt_opts_destroy", CRYPTO)])
    else:
        steps.append(v.call("decrypt", CRYPTO, value=value, command=key_find(key), expect={"value": "foobar"}))
    return steps


def cache(record, expire):
    key, master, value = fixture(record, "local")
    option = v.call("opts_set_key_expiration", EXPIRE, keyExpirationMS=expire)
    steps = v.setup([key], master, extra=(option,))
    for i in range(2):
        if i:
            steps.append(Call((EXPIRE,), None, {"api": PAUSE, "vault": True, "usec": 50000},
                              Contains({"events": [], "success": True}, ("error",))))
        query = key_find(key) if not i or expire else None
        steps.append(v.call("decrypt", EXPIRE, command=query, value=value, expect={"value": "foobar"}))
    return steps


def program(row, name, index):
    require(name in TESTS and type(index) is int and index in TESTS[name], "explicit local key case")
    if name == EXPLICIT:
        steps = explicit(row[name], index)
    elif name == CACHE:
        steps = cache(row[name], 1)
    else:
        _, master = v.fixtures([row])
        steps = create(master, row["custom"], index)
    return v.finish(name, index, steps)


def histories(inputs):
    row, = inputs
    plans = [program(row, k, i) for k, indices in TESTS.items() for i in indices]
    plans.append(v.finish("cache-forever", 0, cache(row[CACHE], 0)))
    return plans
