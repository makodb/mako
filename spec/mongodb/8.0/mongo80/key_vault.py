"""Key management via the public ClientEncryption interface.

Imported documents are published fixtures. No method contacts a
remote provider. New keys use a local provider and the C test
runner's public 96-byte example value.
"""

from base64 import b64decode
from dataclasses import dataclass, replace

from . import replica, stable_client
from .client import ClientHistory, Call
from .terms import Bag, Binary, Bind, Contains, Kind, Long, Millis, Number, Ref, ok, require


SUITE = "key-vault"
PROFILE = replica.VAULT
PREFIX = "mongoc_client_encryption_"
ROOT = "client_side_encryption/unified/"
KEYS = {"getKey": 3, "getKeyByAltName": 3, "getKeys": 3,
        "deleteKey": 4, "addKeyAltName": 4, "removeKeyAltName": 4}
DB, COLL = "keyvault", "datakeys"
LIFE = "client.vault_lifetime"
SEED = "client.vault_fixture"
READ = "client.vault_read"
ALIAS = "client.vault_names"
DROP = "client.vault_delete"
NEW = "client.vault_create"
ALL = "client.vault_list"
FINAL = "client.vault_verify"
RC = {"readConcern": {"level": "majority"}}
WC = {"writeConcern": {"w": "majority"}}
NO_ID = Binary(b64decode("AAAzYXdzYXdzYXdzYXdzYQ=="), 4)
NO_LOCAL = Binary(b64decode("AAAjYWxrZXlsb2NhbGtleQ=="), 4)
NAMES = "keyAltNames"
PRIMARY = "local_key"
OTHER = "alternate_name"
MISSING = "does_not_exist"
PROJECT = {"_id": 0, NAMES: 1}
SORT_NAMES = [{"$project": {"_id": 0, NAMES: "$keyAltNames"}},
              {"$unwind": "$keyAltNames"}, {"$sort": {NAMES: 1}}]


@dataclass(frozen=True)
class Program(ClientHistory):
    """Requires a private one-voter deployment and the encryption-enabled binary."""


def bootstrap(profile=PROFILE):
    require(profile in replica.VAULT_PROFILES, "private key vault replica")
    return replace(replica.bootstrap(), profile=profile, name=replica.SETUPS[profile])


def bootstraps():
    return [bootstrap(profile) for profile in replica.VAULT_PROFILES]


def decoded(x):
    if type(x) is list:
        return [decoded(v) for v in x]
    if type(x) is dict:
        if set(x) == {"$numberInt"}:
            literal = x["$numberInt"]
            require(type(literal) is str and str(int(literal)) == literal and -(2**31) <= int(literal) < 2**31,
                    "canonical int32 in a published fixture")
            return int(literal)
        if set(x) == {"$binary"}:
            item = x["$binary"]
            require(set(item) == {"base64", "subType"} and item["subType"] in ("00", "04", "06"), "key vault binary")
            return Binary(b64decode(item["base64"], validate=True), int(item["subType"], 16))
        if set(x) == {"$date"}:
            return Millis(int(x["$date"]["$numberLong"]))
        if set(x) == {"$uuid"}:
            value = bytes.fromhex(x["$uuid"].replace("-", ""))
            require(len(value) == 16, "invalid UUID")
            return Binary(value, 4)
        return {name: decoded(v) for name, v in x.items()}
    return x


def fixtures(inputs):
    row, = inputs
    keys = decoded(row["documents"])
    require([k["masterKey"]["provider"] for k in keys] == ["aws", "local"] and
            all(Kind.UUID.accepts(k["_id"]) and Kind.BINARY.accepts(k["keyMaterial"]) for k in keys),
            "opaque published key documents")
    master = Binary(b64decode(row["local"], validate=True))
    require(len(master.data) == 96, "published local provider example")
    return keys, master


def event(command):
    return {"name": next(iter(command)), "database": DB, "command": Contains(command)}


def call(method, rule=LIFE, *, command=None, expect=None, **kwargs):
    events = [event(command)] if command else []
    data = {"api": PREFIX + method, "vault": True, **kwargs}
    result = Contains({"events": events, "success": True, **(expect or {})}, ("error",))
    return Call((rule,), next(iter(command)) if command else None, data, result)


def command(doc, expected, rule=SEED):
    request = {"api": "mongoc_database_command_simple", "database": DB, "command": doc}
    fields = {"events": [event(doc)], "success": True, "reply": expected}
    return Call((rule,), next(iter(doc)), request, Contains(fields, ("error",)))


def seed(keys):
    steps = [command({"create": COLL}, ok())]
    if keys:
        steps.append(command({"insert": COLL, "documents": keys, **WC}, ok(n=Number(len(keys), True))))
    return steps


def setup(keys, master, *, provider="local", extra=(), additional=None):
    return seed(keys) + initialize(master, provider=provider, extra=extra, additional=additional)


def initialize(master, *, provider="local", extra=(), additional=None):
    providers = {provider: {"key": master}, **(additional or {})}
    require(set(providers) <= {"local", "local:name1", "local:name2"}
            and all(set(opts) == {"key"} and Kind.BINARY.accepts(opts["key"])
                    and len(opts["key"].data) == 96 for opts in providers.values()), "local providers only")
    return [call("opts_new"), call("opts_set_keyvault_client"),
            call("opts_set_keyvault_namespace", database=DB, collection=COLL),
            call("opts_set_kms_providers", providers=providers),
            *extra, call("new"), call("opts_destroy")]


def readback(cmd, rows):
    cursor = Contains({"id": Long(0), "ns": f"{DB}.{COLL}", "firstBatch": rows})
    return command(cmd, ok(cursor=cursor), FINAL)


def lookup(keys, index, *, by_name):
    key = keys[index - 1] if index else None
    if by_name:
        name = key[NAMES][0] if key else MISSING
        method, args, query = "get_key_by_alt_name", {"keyAltName": name}, {NAMES: name}
    else:
        uid = key["_id"] if key else NO_ID
        method, args, query = "get_key", {"id": uid}, {"_id": uid}
    return call(method, READ, command={"find": COLL, "filter": query, **RC}, expect={"reply": key or {}}, **args)


def remove(label):
    remaining = {"$filter": {"input": "$keyAltNames", "cond": {"$ne": ["$$this", label]}}}
    return [{"$set": {NAMES: {"$cond": [{"$eq": ["$keyAltNames", [label]]}, "$$REMOVE", remaining]}}}]


def change(key, label, *, adding, missing=False):
    uid = NO_LOCAL if missing else key["_id"]
    update = {"$addToSet": {NAMES: label}} if adding else remove(label)
    method = "add_key_alt_name" if adding else "remove_key_alt_name"
    cmd = {"findAndModify": COLL, "query": {"_id": uid}, "update": update, **WC}
    action = call(method, ALIAS, id=uid, keyAltName=label, command=cmd, expect={"reply": {} if missing else key})
    new = dict(key)
    if not missing:
        aliases = list(key.get(NAMES, []))
        if adding and label not in aliases:
            aliases.append(label)
        if not adding and label in aliases:
            aliases.remove(label)
        if aliases:
            new[NAMES] = aliases
        else:
            new.pop(NAMES, None)
    return action, new


def alias_steps(key, index, *, adding):
    cases = ((("new_key_alt_name",), (PRIMARY,), (PRIMARY, PRIMARY), (PRIMARY, "another_name")) if adding
             else ((MISSING,), (MISSING,), (OTHER,), (OTHER, PRIMARY)))
    for label in cases[index]:
        step, key = change(key, label, adding=adding, missing=not index)
        yield step
    if adding and index == 3:
        rows = [{NAMES: label} for label in sorted(key[NAMES])]
        yield readback({"aggregate": COLL, "pipeline": SORT_NAMES, "cursor": {}}, rows)
    elif adding and index or not adding and index == 2:
        yield readback({"find": COLL, "filter": {}, "projection": PROJECT}, [{NAMES: key[NAMES]}])
    # A second, full read verifies all preserved fields and specifically
    # the absence of keyAltNames after removal of the last entry.
    yield readback({"find": COLL, "filter": {}, **RC}, [key])


def erase(uid, count):
    cmd = {"delete": COLL, "deletes": [{"q": {"_id": uid}, "limit": 1}], **WC}
    result = Contains({"deletedCount": Number(count, True)})
    return call("delete_key", DROP, id=uid, command=cmd, expect={"reply": result})


def deletion(keys, index):
    uid = [NO_ID, keys[0]["_id"], keys[1]["_id"], keys[0]["_id"]][index]
    for _ in range(2 if index == 3 else 1):
        after = [k for k in keys if k["_id"] != uid]
        yield erase(uid, len(keys) - len(after))
        keys = after
    yield readback({"find": COLL, "filter": {}, "sort": {"_id": 1}, **RC}, keys)


def generated(n, *, names=None, provider="local", material_input=None):
    identifier = Ref(f"keyId{n}", Kind.UUID)
    material = Ref(f"material{n}", Kind.BINARY)
    created = Ref(f"creation{n}", Kind.WALL_TIME)
    recorded = {"_id": identifier, "keyMaterial": material, "status": 0,
                "creationDate": created, "updateDate": created, "masterKey": {"provider": provider}}
    setup_calls = [call("datakey_opts_new", NEW)]
    if names:
        recorded[NAMES] = Bag(list(names)) if len(names) > 1 else list(names)
    if names is not None:
        setup_calls.append(call("datakey_opts_set_keyaltnames", NEW, keyAltNames=list(names)))
    if material_input is not None:
        setup_calls.append(call("datakey_opts_set_keymaterial", NEW, keyMaterial=material_input))
    doc = {**recorded, "_id": Bind(identifier.name, identifier.kind, fresh=True),
           "keyMaterial": Bind(material.name, material.kind, fresh=True),
           "creationDate": Bind(created.name, created.kind)}
    request = {"insert": COLL, "documents": [doc], **WC}
    setup_calls.extend([call("create_datakey", NEW, provider=provider, command=request, expect={"id": identifier}),
                        call("datakey_opts_destroy", NEW)])
    return setup_calls, recorded


def listing(index):
    keys = []
    for n in range(index):
        calls, key = generated(n, names=("abc",) if index == 1 else None)
        yield from calls
        keys.append(key)
    yield call("get_keys", ALL, command={"find": COLL, "filter": {}, **RC}, expect={"rows": Bag(keys)})


def program(inputs, name, index):
    require(name in KEYS and type(index) is int and 0 <= index < KEYS[name], "key management source")
    keys, master = fixtures(inputs)
    if name == "getKeys":
        steps = setup([], master) + list(listing(index))
    elif name in ("getKey", "getKeyByAltName"):
        steps = setup(keys, master) + [lookup(keys, index, by_name=name == "getKeyByAltName")]
    elif name == "deleteKey":
        steps = setup(keys, master) + list(deletion(keys, index))
    else:
        initial = keys[1].copy()
        adding = name == "addKeyAltName"
        if adding:
            initial.pop(NAMES)
        else:
            initial[NAMES] = [OTHER, PRIMARY]
        steps = setup([initial], master) + list(alias_steps(initial, index, adding=adding))
    return finish(name, index, steps)


def finish(name, index, steps):
    compiled = tuple(stable_client.annotate(c, None) for c in (*steps, call("destroy")))
    return Program(f"vault-{name}-{index}", compiled, PROFILE)


def histories(inputs):
    return [program(inputs, key, i) for key, count in KEYS.items() for i in range(count)]
