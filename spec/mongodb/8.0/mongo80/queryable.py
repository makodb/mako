"""Queryable Encryption with public explicit payloads and automatic decryption.

Each history owns one replica, a plain client for setup and stored data,
and a separate application client using bypassQueryAnalysis.
"""

from base64 import b64decode
from dataclasses import dataclass, replace

from . import key_vault as vault, replica, stable_client
from .client import Call, ClientHistory
from .terms import Binary, Contains, Kind, Long, require


PROFILE = replica.QUERYABLE
SUITE = "queryable"
DB = "default"
COLL = "default"
NAMESPACE = DB + "." + COLL
SAFE = "__safeContent__"
INDEX = {"name": SAFE + "_1", "key": {SAFE: 1}}
PLAIN = "client.qe_plain"
CREATE = "client.qe_create"
BYPASS = "client.qe_bypass"
WRITE = "client.qe_insert"
DECRYPT = "client.qe_decrypt"
STORED = "client.qe_stored"
OPTS = "mongoc_auto_encryption_opts_"
ENABLE = "mongoc_client_enable_auto_encryption"
FIRST = Binary(b64decode("EjRWeBI0mHYSNBI0VniQEg=="), 4)
SECOND = Binary(b64decode("q83vqxI0mHYSNBI0VniQEg=="), 4)
TAG = Binary(b64decode("31eCYlbQoVboc5zwC8IoyJVSkag9PxREka8dkmbXJeY="))
INDEXED = "encryptedIndexed"
FIELDS = {"fields": [{"keyId": FIRST, "path": INDEXED, "bsonType": "string",
                      "queries": {"queryType": "equality", "contention": Long(0)}},
                     {"keyId": SECOND, "path": "encryptedUnindexed", "bsonType": "string"}]}


@dataclass(frozen=True)
class Program(ClientHistory):
    """The application and storage observations come from independent clients."""


def bootstrap():
    return replace(replica.bootstrap(), name=replica.SETUPS[PROFILE], profile=PROFILE)


def fixtures(inputs):
    row, = inputs
    key, = vault.decoded(row["documents"])
    master = Binary(b64decode(row["local"], validate=True))
    require(key["_id"] == FIRST and key["masterKey"] == {"provider": "local"}
            and Kind.BINARY.accepts(key["keyMaterial"]) and len(master.data) == 96, "local QE fixture")
    payload = vault.decoded(row["indexed"])
    require(Kind.ENCRYPTED.accepts(payload), "expected encrypted input")
    return key, master, payload


def state(coll=COLL):
    return {name + "Collection": f"enxcol_.{coll}.{name}" for name in ("esc", "ecoc")}


def event(doc, db=DB):
    return {"name": next(iter(doc)), "database": db, "command": Contains(doc)}


def call(rule, api, *, events=(), result=None, plain=False, **args):
    case = {"api": api, **args}
    if plain:
        case["clientSlot"] = 1
    pattern = Contains({"success": True, "events": list(events), **(result or {})}, ("error",))
    return Call((rule,), events[0]["name"] if events else None, case, pattern)


def plain():
    return call(PLAIN, "mongoc_client_new", plain=True)


def seed(keys):
    require(keys, "nonempty QE key fixtures")
    for cmd in vault.seed(keys):
        yield replace(cmd, rules=(PLAIN,), request={**cmd.request, "clientSlot": 1})


def create(fields, *, coll=COLL, db=DB, plain=True):
    clustered = {"clusteredIndex": {"key": {"_id": 1}, "unique": True}}
    commands = [event({"create": name, **clustered}, db) for name in state(coll).values()]
    options = {"encryptedFields": fields}
    commands.extend((event({"create": coll, **options}, db), event({"createIndexes": coll, "indexes": [INDEX]}, db)))
    return call(CREATE, "mongoc_database_create_collection", events=commands, result={"name": coll},
                database=db, collection=coll, opts=options, plain=plain)


def configure(master, fields_map=None, *, schema_map=None, provider="local"):
    def option(method, **args):
        return call(BYPASS, OPTS + method, queryable=True, **args)

    yield option("new")
    yield option("set_keyvault_namespace", database=vault.DB, collection=vault.COLL)
    require(provider in ("local", "local:name2"), "local application key provider")
    yield option("set_kms_providers", providers={provider: {"key": master}})
    yield option("set_bypass_query_analysis", bypassQueryAnalysis=True)
    if fields_map is not None:
        yield option("set_encrypted_fields_map", encryptedFieldsMap=fields_map)
    if schema_map is not None:
        yield option("set_schema_map", schemaMap=schema_map)
    yield call(BYPASS, ENABLE, queryable=True)
    yield option("destroy")


def schema(fields):
    return {"type": 1, "schema": {NAMESPACE: {**state(), **fields}}}


def vault_metadata():
    # The C client uses the same connection machinery for key vault reads.
    return event({"listCollections": 1, "filter": {"name": vault.COLL}}, vault.DB)


def lookup(ids):
    query = {"$or": [{"_id": {"$in": ids}}, {vault.NAMES: {"$in": []}}]}
    return event({"find": vault.COLL, "filter": query, "$db": vault.DB, **vault.RC}, vault.DB)


def insert(doc, fields, *, remote=False):
    cmds = [event({"listCollections": 1, "filter": {"name": COLL}})] if remote else []
    cmds.append(event({"insert": COLL, "documents": [doc], "ordered": True, "encryptionInformation": schema(fields)}))
    return call(WRITE, "mongoc_collection_insert_one", events=cmds, result={"reply": Contains({"insertedCount": 1})},
                document=doc, database=DB, collection=COLL)


def find(query, rows, *, keys=None, plain=False):
    events = [event({"find": COLL, "filter": query})]
    if keys:
        events.extend((vault_metadata(), lookup(keys)))
    return call(STORED if plain else DECRYPT, "mongoc_collection_find_with_opts", events=events,
                result={"rows": rows}, filter=query, database=DB, collection=COLL, plain=plain)


def finish(name, steps):
    return Program("qe-" + name, tuple(stable_client.annotate(c, None) for c in steps), PROFILE)


def bypass(inputs):
    key, master, payload = fixtures(inputs)
    doc = {"_id": 1, INDEXED: payload}
    application = Contains({"_id": 1, INDEXED: "123"})
    storage = {"_id": 1, INDEXED: Kind.ENCRYPTED, SAFE: [TAG]}
    return finish("published-bypass", [plain(), *seed([key]), create(FIELDS), *configure(master),
                                      insert(doc, FIELDS, remote=True),
                                      find({"_id": 1}, [application], keys=[FIRST]),
                                      find({}, [storage], plain=True)])


def applies(plan):
    # The decryption event tests use automatic decryption on the key vault
    # fixture. They have a separate, exact registration in vault_programs.
    if type(plan) is vault.Program and plan.profile == replica.VAULT_FAULTS:
        return False
    # The KMS constructor uses the same API with automatic analysis
    # disabled. Its complete input is checked by vault_programs.
    if (type(plan) is vault.Program and plan.profile == vault.PROFILE and len(plan.steps) == 1
            and any(plan.steps[0].request.get(mark) is True for mark in ("kmsTLS", "kmsSetup"))):
        return False
    return plan.profile == PROFILE or isinstance(plan, Program) or any(
        "queryable" in s.request or s.request.get("api") == ENABLE or s.request.get("api", "").startswith(OPTS)
        for s in plan.steps)


def histories(inputs):
    from . import qe_prose_creation
    from . import qe_prose_equality
    from . import crypt_commands, key_contexts, provider_lookup
    from . import classic, classic_controls, classic_live, classic_predicates, classic_special, classic_types
    from . import classic_storage
    from . import kms_configuration, kms_master, shared_settings, vault_names
    from . import qe_connect, qe_credentials, qe_generated, qe_plain, qe_pools
    from . import qe_bulk, qe_catalog, qe_compact, qe_crud, qe_equality, qe_explicit, qe_fields, qe_prose, qe_validator
    return [bypass(inputs), *qe_explicit.histories(inputs), *qe_prose.histories(inputs),
            *qe_prose_equality.histories(inputs), *qe_prose_creation.histories(inputs),
            *qe_crud.histories(inputs), *qe_fields.histories(inputs), *qe_catalog.histories(inputs),
            *qe_validator.histories(inputs), *qe_equality.histories(inputs), *qe_bulk.histories(inputs),
            *qe_validator.server_controls(inputs),
            *qe_plain.histories(inputs),
            *qe_compact.histories(inputs), *classic.histories(inputs), *classic_types.histories(inputs),
            *classic_predicates.histories(inputs), *classic_live.histories(inputs), *classic_special.histories(inputs),
            *classic_controls.histories(inputs),
            *classic_storage.histories(inputs),
            *kms_configuration.histories(), *kms_master.histories(), *kms_master.token_histories(),
            *qe_generated.histories(inputs), *qe_credentials.histories(inputs), *qe_pools.histories(inputs),
            *qe_connect.histories(inputs), crypt_commands.history(), *key_contexts.histories(),
            *provider_lookup.histories(inputs), *vault_names.histories(), *shared_settings.histories()]
