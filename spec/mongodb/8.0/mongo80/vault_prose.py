"""Client-side encryption prose examples using the public local provider."""

from base64 import b64decode
from dataclasses import replace

from . import classic_live, key_vault as v, queryable as q, vault_explicit as local, vault_writes as w
from .terms import Advanced, Bag, Binary, Bind, Contains, Kind, Long, Number, Ref, ok, require


CUSTOM = "client.vault_custom_fixture"
INDEX = "client.vault_alias_index"
CONFLICT = "client.vault_alias_conflict"
REPEAT = "client.vault_alias_repeat"
REWRAP = "client.vault_prose_rewrap"
VERSION = "client.vault_rewrap_version"
PINNED = (1, 21, 3)
PROVIDER = "client.vault_required_provider"
COLD = "client.vault_cold_rewrap"
ALIAS = "client.vault_prose_alias"
APPLICATION = "client.vault_prose_application"
PAYLOAD = Ref("proseCiphertext", Kind.ENCRYPTED)


def custom(master, row):
    material = Binary(b64decode(row["material"], validate=True))
    identifier = Binary(b64decode(row["replacement"], validate=True), 4)
    expected = Binary(b64decode(row["expected"], validate=True), 6)
    require(len(material.data) == 96 and identifier.data == bytes(16) and len(expected.data) == 82,
            "review the published encryption example")
    steps = v.setup([], master)
    create, generated = v.generated(0, material_input=material)
    steps.extend(create)
    modified = {**generated, "_id": identifier}
    steps.extend([
        v.readback({"find": v.COLL, "filter": {}, **v.RC}, [generated]),
        v.erase(generated["_id"], 1),
        v.command({"insert": v.COLL, "documents": [modified], **v.WC}, ok(n=Number(1, True)), CUSTOM),
        v.call("encrypt_opts_new", CUSTOM),
        v.call("encrypt_opts_set_algorithm", CUSTOM, algorithm=local.DETERMINISTIC),
        v.call("encrypt_opts_set_keyid", CUSTOM, id=identifier),
        v.call("encrypt", CUSTOM, value="test", command=local.key_find(modified), expect={"value": expected}),
        v.call("encrypt_opts_destroy", CUSTOM),
    ])
    return v.finish("prose", 1, steps)


def conflict(call):
    expected = Contains({"success": False, "error": 11000,
                         "events": call.expect.fields["events"]}, ("id",))
    return replace(call, rules=(CONFLICT,), expect=expected)


def unique(master, adding):
    index = {"name": "keyAltNames_1", "key": {v.NAMES: 1}, "unique": True,
             "partialFilterExpression": {v.NAMES: {"$exists": True}}}
    steps = [*v.seed([]), v.command({"createIndexes": v.COLL, "indexes": [index], **v.WC}, ok(), INDEX),
             *v.initialize(master)]
    first, original = v.generated(0, names=["def"])
    second, new = v.generated(1, names=None if adding else ["abc"])
    steps.extend(first)
    steps.extend(second)
    if adding:
        add, new = v.change(new, "abc", adding=True)
        steps.append(add)
        for key, label in ((new, "abc"), (new, "def"), (original, "def")):
            op, _ = v.change(key, label, adding=True)
            steps.append(conflict(op) if key is new and label == "def" else replace(op, rules=(REPEAT,)))
    else:
        for slot, label in enumerate(("abc", "def"), 2):
            calls, _ = v.generated(slot, names=[label])
            steps.extend(conflict(c) if c.command == "insert" else c for c in calls)
    steps.append(v.readback({"find": v.COLL, "filter": {}, **v.RC}, Bag([original, new])))
    return v.finish("prose-unique", 1 + int(adding), steps)


def encrypt(key, value, rule, *, alternate=False):
    yield v.call("encrypt_opts_new", rule)
    yield v.call("encrypt_opts_set_algorithm", rule, algorithm=local.DETERMINISTIC)
    if alternate:
        yield v.call("encrypt_opts_set_keyaltname", rule, keyAltName=key[v.NAMES][0])
    else:
        yield v.call("encrypt_opts_set_keyid", rule, id=key["_id"])
    expected = PAYLOAD if alternate else Bind(PAYLOAD.name, PAYLOAD.kind)
    yield v.call("encrypt", rule, value=value, command=None if alternate else local.key_find(key),
                 expect={"value": expected})
    yield v.call("encrypt_opts_destroy", rule)


def second(call):
    return replace(call, request={**call.request, "clientSlot": 1, "secondEncryption": True})


def rewrap_policy(version, *, c_driver):
    """Separate the historical method restriction from the current C build prerequisite."""
    require(type(version) is tuple and len(version) == 3
            and all(type(n) is int and n >= 0 for n in version) and type(c_driver) is bool,
            "a release triple and an implementation flag")
    if c_driver and version < (1, 21, 0):
        return "feature-unavailable"
    if version in ((1, 5, 0), (1, 5, 1)):
        return "method-error"
    return "no-version-objection"


def rewrap(master):
    create, key = v.generated(0)
    rotate, updated = w.rewrap({}, "local", key)
    require(rewrap_policy(PINNED, c_driver=True) == "no-version-objection", "supported rewrap dependency")
    version = ".".join(map(str, PINNED))
    rotate = replace(rotate, rules=(*rotate.rules, VERSION), request={**rotate.request, "observeCryptVersion": True},
                     expect=replace(rotate.expect, fields={**rotate.expect.fields, "cryptVersion": version}))
    decrypt = dict(value=PAYLOAD, expect={"value": "test"})
    steps = [
        *v.setup([], master), *create, *encrypt(key, "test", REWRAP),
        replace(q.plain(), rules=(REWRAP,)),
        *(second(c) for c in v.initialize(master)),
        second(v.call(w.META + "new", w.RESULT)),
        second(rotate), second(w.inspect(True)),
        second(v.call(w.META + "destroy", w.RESULT)),
        v.call("decrypt", REWRAP, **decrypt),
        second(v.call("decrypt", REWRAP, **decrypt)),
        second(v.call("destroy")),
        w.read([updated]),
        # An independent cold lookup checks the stored key beyond the two live caches.
        *(second(c) for c in v.initialize(master)),
        second(v.call("decrypt", COLD, command=local.key_find(updated), **decrypt)),
        second(v.call("destroy")),
    ]
    return v.finish("prose-rewrap", 1, steps)


def missing_provider(master):
    op = v.call("rewrap_many_datakey", PROVIDER, filter={}, masterKey={}, missingProvider=True)
    expected = Contains({"success": False, "events": [], "invalidEncryptionArgument": True,
                         "missingProvider": True, "error": Kind.POSITIVE})
    steps = [*v.setup([], master), v.call(w.META + "new", w.RESULT),
             replace(op, expect=expected), v.call(w.META + "destroy", w.RESULT)]
    return v.finish("prose-rewrap", 2, steps)


def application(master):
    label = "hello local"
    create, key = v.generated(0, names=["local_altname"])
    read = v.readback({"find": v.COLL, "filter": {"_id": key["_id"]}, **v.RC}, [key])
    payload = {"_id": "local", "value": PAYLOAD}
    match = {"_id": "local"}
    steps = [replace(q.plain(), rules=(ALIAS,))]
    for op in (*v.setup([], master), *create, read, *encrypt(key, label, ALIAS),
               *encrypt(key, label, ALIAS, alternate=True), v.call("destroy")):
        steps.append(replace(op, request={**op.request, "clientSlot": 1}))
    steps.extend(classic_live.configure(master))
    event = q.event({"insert": "coll", "documents": [payload], "ordered": True}, "db")
    steps.append(q.call(APPLICATION, "mongoc_collection_insert_one", database="db", collection="coll",
                        document=payload, events=[event], result={"reply": Contains({"insertedCount": 1})}))
    query = q.event({"find": "coll", "filter": match}, "db")
    steps.append(q.call(APPLICATION, "mongoc_collection_find_with_opts", database="db", collection="coll",
                        filter=match, events=[query, q.lookup([key["_id"]])],
                        result={"rows": [{"_id": "local", "value": label}]}))
    return q.finish("prose-local", steps)


DEFAULT = "client.vault_range_size"
EXPLICIT = "client.vault_range_explicit"
ZERO = "client.vault_range_zero"


def range_size(key, rule, size, **settings):
    yield v.call("encrypt_opts_new", rule)
    yield v.call("encrypt_opts_set_keyid", rule, id=key["_id"])
    yield v.call("encrypt_opts_set_algorithm", rule, algorithm="Range")
    yield v.call("encrypt_opts_set_contention_factor", rule, contention=Long(0))
    yield v.call("encrypt_range_opts_new", rule)
    for k, value in {"min": 0, "max": 1000, **settings}.items():
        option = "trim_factor" if k == "trimFactor" else k
        yield v.call("encrypt_range_opts_set_" + option, rule, **{k: value})
    yield v.call("encrypt_opts_set_range_opts", rule)
    yield v.call("encrypt_range_opts_destroy", rule)
    command = local.key_find(key) if rule == DEFAULT else None
    yield v.call("encrypt", rule, command=command, value=123, observePayloadSize=True,
                 expect={"payloadSize": size, "subtype": 6})
    yield v.call("encrypt_opts_destroy", rule)


def range_defaults(master):
    create, key = v.generated(0)
    size = Ref("defaultSize", Kind.POSITIVE)
    return v.finish("prose-range", 1, [
        *v.setup([], master), *create,
        *range_size(key, DEFAULT, Bind(size.name, size.kind)),
        *range_size(key, EXPLICIT, size, sparsity=Long(2), trimFactor=6),
        *range_size(key, ZERO, Advanced(size), trimFactor=0),
    ])


def fixture(rows):
    row, = rows
    return Binary(b64decode(row["master"], validate=True))


def histories(rows):
    row, = rows
    master = fixture(rows)
    return [custom(master, row), unique(master, False), unique(master, True),
            rewrap(master), missing_provider(master), range_defaults(master)]
